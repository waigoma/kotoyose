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
