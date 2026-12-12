import assert from "node:assert/strict";
import test from "node:test";
import { createRouter, parseHash } from "./router.js";

const keys = new Set(["dashboard", "aliases"]);

test("parseHash splits page, decoded rest, and query; unknown pages fall back", () => {
  const route = parseHash("#/aliases/a%2Fb/x?family=claude&attention=1", keys);
  assert.equal(route.page, "aliases");
  assert.deepEqual(route.rest, ["a/b", "x"]);
  assert.equal(route.query.get("family"), "claude");
  assert.equal(parseHash("#/nope/x", keys).page, "dashboard");
  assert.equal(parseHash("", keys).page, "dashboard");
  assert.deepEqual(parseHash("#/aliases/%E0%A4%A", keys).rest, ["%E0%A4%A"], "malformed escapes stay as typed");
});

test("a navigation that loads after a newer one is dropped; the shown page is torn down on the next navigation", async () => {
  globalThis.location = { hash: "#/aliases/first" };
  const events = [];
  const pending = [];
  const main = { isConnected: true };
  const router = createRouter({
    pages: {
      dashboard: () => events.push("dashboard"),
      aliases: (_main, { rest, config }) => {
        events.push(`aliases:${rest[0]}:${config.name}`);
        return () => events.push(`teardown:${rest[0]}`);
      },
    },
    load: () => new Promise((resolve) => pending.push(resolve)),
    frame: ({ data }) => ({ main, context: { config: data } }),
    hooks: {
      navigate: ({ page, pageChanged }) => events.push(`navigate:${page}:${pageChanged}`),
      afterPage: () => events.push("after"),
    },
  });
  const first = router.render();
  location.hash = "#/aliases/second";
  const second = router.render();
  pending[1]({ name: "new" });
  await second;
  pending[0]({ name: "old" });
  await first;
  assert.deepEqual(events, [
    "navigate:aliases:false", "navigate:aliases:false",
    "aliases:second:new", "after",
  ]);
  location.hash = "#/dashboard";
  const third = router.render();
  pending[2]({ name: "x" });
  await third;
  assert.deepEqual(events.slice(4), ["teardown:second", "navigate:dashboard:true", "dashboard", "after"]);
});

test("a page can ask whether its render is still the latest navigation", async () => {
  const main = { isConnected: true };
  const seen = [];
  let release;
  const router = createRouter({
    pages: { dashboard: () => {}, aliases: async (_main, { rest, isCurrent }) => {
      seen.push([rest[0], isCurrent()]);
      if (rest[0] === "a") await new Promise((resolve) => { release = resolve; });
      seen.push([rest[0], isCurrent()]);
    } },
    load: async () => ({}),
    frame: () => ({ main, context: {} }),
  });
  globalThis.location = { hash: "#/aliases/a" };
  const first = router.render();
  await new Promise((resolve) => setTimeout(resolve, 0));
  location.hash = "#/aliases/b";
  await router.render();
  release();
  await first;
  assert.deepEqual(seen, [["a", true], ["b", true], ["b", true], ["a", false]]);
});

test("a move within the shown page goes to its select; a changed list or a refresh draws the page again", async () => {
  globalThis.location = { hash: "#/aliases/a" };
  const events = [];
  let accept = true;
  let refresh;
  const main = { isConnected: true };
  const router = createRouter({
    pages: { dashboard: () => {}, aliases: (_main, context) => {
      events.push(`render:${context.rest[0]}`);
      refresh = context.refresh;
      return {
        teardown: () => events.push("teardown"),
        select: async ({ rest, config }) => { events.push(`select:${rest[0]}:${config}`); return accept; },
      };
    } },
    load: async () => ({ config: "fresh" }),
    frame: () => { events.push("frame"); return { main, context: {} }; },
    reuseFrame: ({ data }) => { events.push("reuse"); return { config: data.config }; },
    hooks: { afterPage: () => events.push("after") },
  });
  await router.render();
  location.hash = "#/aliases/b";
  await router.render();
  assert.deepEqual(events, ["frame", "render:a", "after", "reuse", "select:b:fresh", "after"]);

  events.length = 0;
  accept = false;
  location.hash = "#/aliases/c";
  await router.render();
  assert.deepEqual(events, ["reuse", "select:c:fresh", "teardown", "frame", "render:c", "after"]);

  events.length = 0;
  await refresh({ notice: "Saved." });
  assert.deepEqual(events, ["teardown", "frame", "render:c", "after"]);
});

test("frame returning null stops before the page renders", async () => {
  globalThis.location = { hash: "#/dashboard" };
  let rendered = false;
  const router = createRouter({
    pages: { dashboard: () => { rendered = true; } },
    load: async () => ({}),
    frame: () => null,
  });
  await router.render();
  assert.equal(rendered, false);
});

test("beforeNavigate: a blocked hash change puts the shown hash back, and a yes follows the latest target", async () => {
  const replaced = [];
  globalThis.history = { state: null, replaceState: (_state, _title, url) => { replaced.push(url); location.hash = url; } };
  globalThis.location = { hash: "#/aliases/edit" };
  const rendered = [];
  let answer;
  let asked = 0;
  const router = createRouter({
    pages: { dashboard: () => {}, aliases: (_main, { rest }) => { rendered.push(rest[0] || "list"); } },
    load: async () => ({}),
    frame: () => ({ main: { isConnected: true }, context: {} }),
    hooks: {
      beforeNavigate: ({ from, to }) => {
        asked += 1;
        assert.equal(from, "#/aliases/edit");
        if (to === "#/dashboard") return false;
        return new Promise((resolve) => { answer = resolve; });
      },
    },
  });
  await router.render();
  assert.deepEqual(rendered, ["edit"]);

  location.hash = "#/dashboard";
  await router.onHashChange();
  assert.deepEqual(replaced, ["#/aliases/edit"], "a plain false restores the address");
  assert.deepEqual(rendered, ["edit"]);

  location.hash = "#/aliases/other";
  const pending = router.onHashChange();
  assert.equal(location.hash, "#/aliases/edit", "the address shows the panel while the question is open");
  location.hash = "#/aliases";
  await router.onHashChange();
  assert.equal(asked, 2, "a second change while asking does not ask again");
  answer(false);
  await pending;
  assert.deepEqual(rendered, ["edit"], "Keep editing stays");

  location.hash = "#/aliases/other";
  const second = router.onHashChange();
  answer(true);
  await second;
  assert.equal(location.hash, "#/aliases/other", "Discard follows the link");
  await router.onHashChange();
  assert.deepEqual(rendered, ["edit", "other"]);
  assert.equal(asked, 3, "the agreed navigation is not asked about again");
});

test("an in-app link is asked about before the hash changes, so a held link adds no history entry", async () => {
  globalThis.location = { hash: "#/aliases/edit" };
  globalThis.history = { state: null, replaceState: () => assert.fail("a link needs no restore") };
  let dirty = true;
  let answer;
  const router = createRouter({
    pages: { dashboard: () => {}, aliases: () => {} },
    load: async () => ({}),
    frame: () => ({ main: { isConnected: true }, context: {} }),
    hooks: { beforeNavigate: () => (dirty ? new Promise((resolve) => { answer = resolve; }) : true) },
  });
  await router.render();
  const click = (href, extra = {}) => {
    const link = { getAttribute: (name) => ({ href, ...extra })[name] ?? null };
    const event = { button: 0, target: { closest: () => link }, preventDefault() { this.defaultPrevented = true; } };
    router.onClick(event);
    return event;
  };
  assert.equal(click("#/dashboard").defaultPrevented, true, "held while the question is open");
  assert.equal(location.hash, "#/aliases/edit");
  answer(true);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(location.hash, "#/dashboard", "followed after Discard");
  dirty = false;
  location.hash = "#/aliases/edit";
  assert.equal(click("#/dashboard").defaultPrevented, undefined, "nothing to lose: the link works as usual");
  assert.equal(click("https://example.com").defaultPrevented, undefined, "only in-app hash links are guarded");
});
