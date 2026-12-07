import assert from "node:assert/strict";
import { test } from "node:test";
import { installFakeDom } from "./support/fake-dom.mjs";

installFakeDom();
const { api } = await import("../assets/console/js/core/api.js");
const { fetchSessionsPage, sessionsCard } = await import("../assets/console/js/pages/executions/list.js");

test("Executions requests and labels delegated rows by default and can hide them", async () => {
  const requests = [];
  const direct = { conversation_key: "direct", turn_count: 1 };
  const delegated = {
    conversation_key: "delegate-example",
    turn_count: 1,
    delegation: { parent_conversation_key: "parent", parent_turn_id: "turn-1" },
  };
  globalThis.fetch = async (path) => {
    const query = new URL(path, "https://example.test").searchParams;
    requests.push(query.get("include_subagents"));
    const items = query.has("include_subagents") ? [direct, delegated] : [direct];
    return { ok: true, text: async () => JSON.stringify({ items, total: items.length }) };
  };

  await api.sessions();
  const first = await fetchSessionsPage();
  assert.deepEqual(requests, [null, "true"]);
  const card = sessionsCard({ sessions: first.items, total: first.total, isAlive: () => true });
  const toggle = card.all("input").find((input) => input.getAttribute("type") === "checkbox");
  const badge = () => card.all("span").find((span) =>
    span.className.includes("state-chip") && span.textContent === "Delegated");
  assert.equal(toggle.checked, true);
  assert.ok(badge());
  assert.match(card.textContent, /Parent: parent/);
  assert.match(card.textContent, /Parent turn: turn-1/);

  toggle.checked = false;
  await toggle.fire("change");
  assert.equal(requests.at(-1), null);
  assert.equal(badge(), undefined);
  assert.match(card.textContent, /direct/);
  assert.doesNotMatch(card.textContent, /delegate-example/);

  toggle.checked = true;
  await toggle.fire("change");
  assert.equal(requests.at(-1), "true");
  assert.ok(badge());
});
