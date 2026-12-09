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
    span.className.includes("chip-delegated") && span.textContent === "Delegated");
  assert.equal(toggle.checked, true);
  assert.ok(badge());
  assert.match(card.textContent, /from parent/);
  assert.equal(badge().getAttribute("title"), "Parent: parent\nParent turn: turn-1");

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

test("Usage recent requests include delegated turns and mark them", async () => {
  const { recentTable } = await import("../assets/console/js/pages/usage/recent.js");
  const requests = [];
  globalThis.fetch = async (path) => {
    requests.push(new URL(path, "https://example.test").searchParams.get("include_subagents"));
    return { ok: true, text: async () => JSON.stringify({ items: [] }) };
  };
  await api.interactions(25, { includeSubagents: true });
  await api.interactions(25);
  assert.deepEqual(requests, ["true", null]);

  const table = recentTable([
    { id: 1, model: "direct-alias", status: "completed", metadata: {} },
    { id: 2, model: "delegated-alias", status: "completed", metadata: { is_subagent: true } },
  ]);
  const chips = table.all("span").filter((span) => span.className.includes("chip-delegated"));
  assert.equal(chips.length, 1);
  assert.match(table.textContent, /delegated-alias/);
});

test("Dashboard recent activity includes delegated turns and marks them", async () => {
  const { renderDashboard } = await import("../assets/console/js/pages/dashboard/index.js");
  const { el } = await import("../assets/console/js/core/dom.js");
  const calls = [];
  const saved = { ...api };
  api.interactions = async (limit, options) => {
    calls.push(options);
    return { items: [
      { id: 1, model: "direct-alias", status: "completed", metadata: {} },
      { id: 2, model: "delegated-alias", status: "completed", metadata: { agent_origin: "subagent" } },
    ] };
  };
  for (const name of ["poolState", "connections", "secrets", "children", "componentsCatalog"]) {
    api[name] = async () => ({});
  }
  try {
    const main = el("main");
    document.body.append(main);
    await renderDashboard(main, { config: {}, counts: {} });
    assert.deepEqual(calls, [{ includeSubagents: true }]);
    const chips = main.all("span").filter((span) => span.className.includes("chip-delegated"));
    assert.equal(chips.length, 1);
    assert.match(main.textContent, /delegated-alias/);
    main.remove();
  } finally {
    Object.assign(api, saved);
  }
});

test("Dashboard maps actionable host update phases", async () => {
  const { hostUpdateItem } = await import("../assets/console/js/pages/dashboard/index.js");
  const action = { label: "Open Updates", href: "#/settings/updates" };
  const view = { supported: true, latest: { version: "v2.4.1" } };
  assert.deepEqual(hostUpdateItem({ ...view, phase: "available" }), {
    tone: "positive",
    title: "Update available — v2.4.1",
    detail: ["Download and install it from Updates."],
    action,
  });
  assert.deepEqual(hostUpdateItem({ ...view, phase: "ready", latest: { version: "2.4.1" } }), {
    tone: "positive",
    title: "Update ready — v2.4.1",
    detail: ["Downloaded and verified. Install it from Updates."],
    action,
  });
  assert.deepEqual(hostUpdateItem({ supported: true, phase: "installed" }), {
    tone: "warning",
    title: "Restart to finish the update",
    detail: ["The new version is installed. Restart the host to use it."],
    action,
  });
  for (const phase of ["idle", "checking", "up_to_date", "downloading", "waiting", "installing", "restarting", "failed"]) {
    assert.equal(hostUpdateItem({ ...view, phase }), null, phase);
  }
  assert.equal(hostUpdateItem({ ...view, phase: "available", supported: false }), null);
  assert.equal(hostUpdateItem({ supported: true, phase: "ready", latest: null }), null);
  assert.equal(hostUpdateItem(undefined), null);
});

test("Dashboard renders and counts a host update and silently ignores a failed update read", async (t) => {
  const { renderDashboard } = await import("../assets/console/js/pages/dashboard/index.js");
  const { renderSidebar } = await import("../assets/console/js/components/nav.js");
  const { el } = await import("../assets/console/js/core/dom.js");
  for (const name of ["poolState", "interactions", "connections", "secrets", "children", "componentsCatalog"]) {
    t.mock.method(api, name, async () => ({}));
  }
  const config = {};
  const counts = {};
  const sidebar = renderSidebar({ current: "dashboard", config, counts });
  const main = el("main");
  document.body.append(sidebar, main);
  t.after(() => { sidebar.remove(); main.remove(); });
  const badge = sidebar.all("span").find((node) => node.getAttribute("data-count") === "dashboard");
  const querySelector = document.querySelector.bind(document);
  t.mock.method(document, "querySelector", (selector) =>
    selector === '[data-count="dashboard"]' ? badge : querySelector(selector));
  const hostUpdate = t.mock.method(api, "hostUpdate", async () => ({
    supported: true, phase: "available", latest: { version: "2.4.1" },
  }));

  const stop = await renderDashboard(main, { config, counts });
  assert.match(main.textContent, /Needs attention.*1 item/);
  assert.match(main.textContent, /Update available — v2\.4\.1/);
  assert.match(main.textContent, /Download and install it from Updates\./);
  const link = main.all("a").find((node) => node.textContent === "Open Updates");
  assert.equal(link?.getAttribute("href"), "#/settings/updates");
  assert.equal(counts.attention, 1);
  assert.equal(badge.textContent, "1");
  stop();

  main.replaceChildren();
  hostUpdate.mock.mockImplementation(async () => { throw new Error("Host update read failed"); });
  const stopAfterFailure = await renderDashboard(main, { config, counts });
  assert.equal(hostUpdate.mock.callCount(), 2);
  assert.match(main.textContent, /Nothing needs attention/);
  assert.doesNotMatch(main.textContent, /Host update read failed|Open Updates/);
  assert.equal(counts.attention, 0);
  assert.equal(badge.textContent, "0");
  stopAfterFailure();
});

test("Executions turn cards, Usage recent table, and Dashboard mark wake turns with Auto", async () => {
  const { renderTurnCard } = await import("../assets/console/js/pages/executions/turns.js");
  const { recentTable } = await import("../assets/console/js/pages/usage/recent.js");
  const { renderDashboard } = await import("../assets/console/js/pages/dashboard/index.js");
  const { el } = await import("../assets/console/js/core/dom.js");

  const wakeTurn = { id: 10, model: "lead", status: "completed", prompt: "<agent-notification>...</agent-notification>", metadata: { turn_origin: "wake" } };
  const normalTurn = { id: 11, model: "lead", status: "completed", prompt: "hi", metadata: {} };

  const wakeCard = renderTurnCard(wakeTurn, 0, null, false, () => {}, () => true);
  const normalCard = renderTurnCard(normalTurn, 1, null, false, () => {}, () => true);
  assert.equal(wakeCard.all("span").filter((s) => s.className.includes("chip-auto") && s.textContent === "Auto").length, 1);
  assert.equal(normalCard.all("span").filter((s) => s.className.includes("chip-auto")).length, 0);

  const table = recentTable([wakeTurn, normalTurn]);
  assert.equal(table.all("span").filter((s) => s.className.includes("chip-auto") && s.textContent === "Auto").length, 1);

  const saved = { ...api };
  api.interactions = async () => ({ items: [wakeTurn, normalTurn] });
  for (const name of ["poolState", "connections", "secrets", "children", "componentsCatalog"]) {
    api[name] = async () => ({});
  }
  try {
    const main = el("main");
    document.body.append(main);
    await renderDashboard(main, { config: {}, counts: {} });
    assert.equal(main.all("span").filter((s) => s.className.includes("chip-auto") && s.textContent === "Auto").length, 1);
    main.remove();
  } finally {
    Object.assign(api, saved);
  }
});
