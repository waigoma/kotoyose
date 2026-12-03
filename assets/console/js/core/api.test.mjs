import assert from "node:assert/strict";
import { test } from "node:test";
import { api } from "./api.js";

function withMockFetch(fn) {
  const calls = [];
  const prevFetch = globalThis.fetch;
  globalThis.fetch = async (path, init = {}) => {
    calls.push({ path, method: init.method, headers: init.headers, body: init.body });
    return {
      status: 200,
      ok: true,
      text: async () => JSON.stringify({ ok: true }),
    };
  };
  return Promise.resolve()
    .then(() => fn(calls))
    .finally(() => {
      globalThis.fetch = prevFetch;
    });
}

test("api_component_paths", async () => {
  await withMockFetch(async (calls) => {
    await api.componentsCatalog();
    await api.engines();
    await api.putEngine("opus/1", { provider: "claude", model: "claude-opus" });
    await api.deleteEngine("opus/1");
    await api.toolsets();
    await api.putToolset("coding", { description: "Coding" });
    await api.deleteToolset("coding");
    await api.places();
    await api.putPlace("win", { on: "child:win", roots: ["C:\\work"] });
    await api.deletePlace("win");
    await api.projects();
    await api.putProject("my proj", { label: "My Proj", place: "host", folder: "/work" });
    await api.deleteProject("my proj");
    await api.tags();
    await api.putTags("alias", "dev/main", ["work", "coding"]);
    await api.placeFolders("win");
    await api.placeFolders("win", "C:\\work");
    await api.createPlaceFolder("win", "C:\\work\\new");
    await api.recentFolders("win");

    assert.deepEqual(
      calls.map((c) => [c.method, c.path]),
      [
        ["GET", "/admin/components/catalog"],
        ["GET", "/admin/engines"],
        ["PUT", "/admin/engines/opus%2F1"],
        ["DELETE", "/admin/engines/opus%2F1"],
        ["GET", "/admin/toolsets"],
        ["PUT", "/admin/toolsets/coding"],
        ["DELETE", "/admin/toolsets/coding"],
        ["GET", "/admin/places"],
        ["PUT", "/admin/places/win"],
        ["DELETE", "/admin/places/win"],
        ["GET", "/admin/projects"],
        ["PUT", "/admin/projects/my%20proj"],
        ["DELETE", "/admin/projects/my%20proj"],
        ["GET", "/admin/tags"],
        ["PUT", "/admin/tags/alias/dev%2Fmain"],
        ["GET", "/admin/places/win/folders"],
        ["GET", "/admin/places/win/folders?path=C%3A%5Cwork"],
        ["POST", "/admin/places/win/folders"],
        ["GET", "/admin/places/win/folders/recent"],
      ],
    );

    assert.deepEqual(JSON.parse(calls[2].body), { provider: "claude", model: "claude-opus" });
    assert.deepEqual(JSON.parse(calls[14].body), { tags: ["work", "coding"] });
    assert.deepEqual(JSON.parse(calls[17].body), { path: "C:\\work\\new" });
  });
});

test("chatStream passes body.selection through unchanged", async () => {
  await withMockFetch(async (calls) => {
    const selection = {
      engine: "opus",
      toolset: "coding",
      place: "host",
      approval: "edit-auto-ask",
      project: "web",
    };
    await api.chatStream(
      {
        model: "adhoc:opus/coding/host",
        stream: true,
        messages: [{ role: "user", content: "hi" }],
        selection,
        cwd: "/work/web",
        reasoning_effort: "high",
      },
      { conversationKey: "chat:1" },
    );
    assert.equal(calls.length, 1);
    assert.equal(calls[0].method, "POST");
    assert.equal(calls[0].path, "/admin/chat/completions");
    const sent = JSON.parse(calls[0].body);
    assert.deepEqual(sent.selection, selection);
    assert.equal(sent.model, "adhoc:opus/coding/host");
    assert.equal(sent.cwd, "/work/web");
    assert.equal(sent.reasoning_effort, "high");
  });
});
