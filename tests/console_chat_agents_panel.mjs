import assert from "node:assert/strict";
import { test as nodeTest } from "node:test";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { withChatCatalog } from "./support/chat-catalog.mjs";
import { installFakeDom, flush } from "./support/fake-dom.mjs";

installFakeDom();
globalThis.location = { hash: "#/chat", pathname: "/admin/ui", search: "", assign() {} };
globalThis.history = { replaceState() {} };

function createMemoryStorage() {
  const map = new Map();
  return {
    getItem: (k) => (map.has(k) ? map.get(k) : null),
    setItem: (k, v) => { map.set(k, String(v)); },
    removeItem: (k) => { map.delete(k); },
    clear: () => { map.clear(); },
  };
}
globalThis.sessionStorage = createMemoryStorage();
globalThis.localStorage = createMemoryStorage();

const consoleDir = process.argv[2] || join(process.cwd(), "assets/console");
const load = (mod) => import(pathToFileURL(join(consoleDir, "js", mod)));
const { api } = await load("core/api.js");
const { el } = await load("core/dom.js");
const { renderChat } = await load("pages/chat/index.js");
const { turnStore } = await load("pages/chat/turn-store.js");
const { createAgentsSync } = await load("pages/chat/agents-sync.js");

const main = el("main");
document.body.append(main);

const config = {
  aliases: {
    "local-claude": { connection: "r-claude", place: "local", cwd: "/tmp/ws" },
  },
  connections: {
    "r-claude": { driver: "claude.agent-sdk" },
  },
  pools: {},
};
const test = withChatCatalog(nodeTest, api, config);

function resetMocks() {
  globalThis.sessionStorage.clear();
  globalThis.localStorage.clear();
  turnStore._resetForTest();
  api.sessions = async () => ({ items: [], total: 0 });
  api.sessionDetail = async () => ({ title: "Chat", turns: [] });
  api.interactionEvents = async () => ({ items: [] });
  api.chatTurns = async () => ({ turns: [] });
  api.agentsSummary = async () => ({ conversations: {} });
  api.conversationAgents = async () => ({
    agents: [],
    pending_notices: 0,
    chain: { count: 0, limit: 30, stopped: false },
    wake_error: null,
    parent_turn_id: null,
  });
  api.cancelAgent = async () => ({ status: "cancelled" });
  api.decideChatApproval = async () => ({ ok: true });
  api.handoffPreview = async () => ({
    handoff_turns_included: 0,
    handoff_turns_total: 0,
    preview_bytes: 0,
    handoff_truncated: false,
  });
}

function findAgentsToggle(root) {
  return root.all("button").find((b) => b.className.includes("chat-agents-toggle"));
}

function findAgentsPanel(root) {
  return root.all("aside").find((a) => a.attributes.id === "chat-agents-panel");
}

test("agents panel toggles, persists in localStorage, and shows empty state", async () => {
  resetMocks();
  const cleanup1 = await renderChat(main, { config, rest: ["chat:agents-1"] });
  await flush();

  const toggle1 = findAgentsToggle(main);
  const panel1 = findAgentsPanel(main);
  assert.ok(toggle1, "Header must contain Agents toggle button");
  assert.ok(panel1, "Layout must contain right-hand Agents panel");
  assert.equal(toggle1.getAttribute("aria-expanded"), "false");
  assert.equal(panel1.hidden, true);

  await toggle1.fire("click");
  assert.equal(toggle1.getAttribute("aria-expanded"), "true");
  assert.equal(panel1.hidden, false);
  assert.equal(globalThis.localStorage.getItem("kotoyose.chat.agentsPanel"), "open");
  assert.ok(panel1.textContent.includes("No background agents"));
  cleanup1();

  // Re-mounting restores open state from localStorage
  const cleanup2 = await renderChat(main, { config, rest: ["chat:agents-1"] });
  await flush();
  assert.equal(findAgentsToggle(main).getAttribute("aria-expanded"), "true");
  assert.equal(findAgentsPanel(main).hidden, false);

  await findAgentsToggle(main).fire("click");
  assert.equal(globalThis.localStorage.getItem("kotoyose.chat.agentsPanel"), "closed");
  assert.equal(findAgentsPanel(main).hidden, true);
  cleanup2();
});

test("agents panel auto-opens on approval, forwards stop and approval decisions, and updates sidebar", async () => {
  resetMocks();
  const cancelled = [];
  const decided = [];
  api.cancelAgent = async (id) => {
    cancelled.push(id);
    return { task_id: id, status: "cancelled" };
  };
  api.decideChatApproval = async (id, decision) => {
    decided.push([id, decision]);
    return { ok: true };
  };
  api.sessions = async () => ({
    items: [
      { conversation_key: "chat:agents-live", title: "Parent chat", model: "local-claude" },
      { conversation_key: "chat:other-busy", title: "Other busy", model: "local-claude" },
    ],
    total: 2,
  });
  api.agentsSummary = async () => ({
    conversations: {
      "chat:agents-live": { running: 1, approvals: 1, pending_notices: 0, parent_turn_id: null, last_wake: null },
      "chat:other-busy": { running: 2, approvals: 0, pending_notices: 0, parent_turn_id: null, last_wake: null },
    },
  });
  api.conversationAgents = async () => ({
    agents: [
      {
        task_id: "task-run-1",
        conversation_id: "delegate-child-1",
        label: "reviewer",
        status: "running",
        started_at: new Date(Date.now() - 12 * 60_000).toISOString(),
        ended_at: null,
        tool: { title: "Bash", status: "in_progress" },
        approvals: [{ request_id: "req-bg-1", title: "Run cargo test", tool_kind: "execute" }],
        delivered: false,
        error: null,
      },
    ],
    pending_notices: 0,
    chain: { count: 30, limit: 30, stopped: true },
    wake_error: null,
    parent_turn_id: null,
  });

  const cleanup = await renderChat(main, { config, rest: ["chat:agents-live"] });
  await flush();

  const toggle = findAgentsToggle(main);
  const panel = findAgentsPanel(main);
  assert.equal(panel.hidden, false, "Panel must auto-open when pending approvals appear");
  assert.ok(toggle.className.includes("is-attention"), "Header button must highlight attention");
  assert.ok(toggle.textContent.includes("1"), "Header button must show running count");
  assert.ok(panel.textContent.includes("reviewer"));
  assert.ok(panel.textContent.includes("12m"));
  assert.ok(panel.textContent.includes("Bash — running"));
  assert.ok(panel.textContent.includes("30"), "Wake notice for chain.stopped must appear in panel");

  // Sidebar indicators
  const sidebarLinks = main.all("a").filter((a) => a.className.includes("chat-session-item"));
  const parentLink = sidebarLinks.find((a) => a.textContent.includes("Parent chat"));
  const otherLink = sidebarLinks.find((a) => a.textContent.includes("Other busy"));
  const parentBadge = parentLink.all("span").find((s) => s.className.includes("chat-session-agents"));
  const otherBadge = otherLink.all("span").find((s) => s.className.includes("chat-session-agents"));
  assert.equal(parentBadge?.textContent, "1");
  assert.ok(parentBadge?.className.includes("is-attention"));
  assert.equal(otherBadge?.textContent, "2");
  assert.ok(!otherBadge?.className.includes("is-attention"));

  // Approval card inside panel
  const allowBtn = panel.all("button").find((b) => b.textContent === "Allow once");
  assert.ok(allowBtn, "Approval card must be rendered in panel");
  await allowBtn.fire("click");
  await flush();
  assert.deepEqual(decided, [["req-bg-1", "allow_once"]]);

  // Stop button inside panel
  const stopBtn = panel.all("button").find((b) => b.className.includes("chat-agent-stop"));
  assert.ok(stopBtn);
  await stopBtn.fire("click");
  await flush();
  assert.deepEqual(cancelled, ["task-run-1"]);
  cleanup();
});

test("narrow viewport opens agents panel as a modal drawer and closes on Escape", async () => {
  resetMocks();
  const prevMatchMedia = globalThis.window.matchMedia;
  globalThis.window.matchMedia = (q) => ({ matches: q.includes("640px") });
  globalThis.localStorage.setItem("kotoyose.chat.agentsPanel", "open");

  try {
    const cleanup = await renderChat(main, { config, rest: ["chat:drawer-1"] });
    await flush();

    const toggle = findAgentsToggle(main);
    const panel = findAgentsPanel(main);
    const stage = main.all("section").find((s) => s.className.includes("chat-stage"));
    const backdrop = main.all("div").find((d) => d.className.includes("chat-agents-backdrop"));

    // On narrow viewports, drawer stays closed on initial load even if desktop was open
    assert.equal(panel.hidden, true);
    assert.equal(backdrop.hidden, true);

    await toggle.fire("click");
    assert.equal(panel.hidden, false);
    assert.equal(panel.getAttribute("data-drawer-open"), "");
    assert.equal(backdrop.hidden, false);
    assert.equal(stage.inert, true);

    await document.fire("keydown", { key: "Escape", defaultPrevented: false, preventDefault() {} });
    assert.equal(panel.hidden, true);
    assert.equal(backdrop.hidden, true);
    assert.equal(stage.inert, false);
    cleanup();
  } finally {
    globalThis.window.matchMedia = prevMatchMedia;
  }
});

test("open agents panel on a desktop-to-narrow resize shows the modal backdrop and inerts the background", async () => {
  resetMocks();
  const win = globalThis.window;
  const prevMatchMedia = win.matchMedia;
  const prevAdd = win.addEventListener;
  const prevRemove = win.removeEventListener;
  const resizeListeners = new Set();
  win.addEventListener = (name, cb) => { if (name === "resize") resizeListeners.add(cb); };
  win.removeEventListener = (name, cb) => { if (name === "resize") resizeListeners.delete(cb); };
  const fireResize = () => { for (const cb of [...resizeListeners]) cb({}); };
  let narrow = false;
  win.matchMedia = (q) => ({ matches: narrow && q.includes("640px") });
  globalThis.localStorage.setItem("kotoyose.chat.agentsPanel", "open");

  let cleanup = null;
  try {
    cleanup = await renderChat(main, { config, rest: ["chat:resize-1"] });
    await flush();

    const panel = findAgentsPanel(main);
    const stage = main.all("section").find((s) => s.className.includes("chat-stage"));
    const backdrop = main.all("div").find((d) => d.className.includes("chat-agents-backdrop"));
    assert.equal(panel.hidden, false, "Desktop open state must be restored");
    assert.equal(backdrop.hidden, true);
    assert.ok(!stage.inert);

    // Viewport shrinks to <= 640px while the panel is open; no reopen or toggle happens.
    narrow = true;
    fireResize();
    assert.equal(panel.hidden, false);
    assert.equal(backdrop.hidden, false, "Backdrop must appear once the open panel becomes a narrow drawer");
    assert.equal(stage.inert, true, "Background must be inert once the open panel becomes a narrow drawer");

    // Widening back to desktop releases the backdrop and the inert background.
    narrow = false;
    fireResize();
    assert.equal(backdrop.hidden, true);
    assert.ok(!stage.inert);

    cleanup();
    cleanup = null;
    assert.equal(resizeListeners.size, 0, "Resize listener must be removed on cleanup");
  } finally {
    cleanup?.();
    win.matchMedia = prevMatchMedia;
    win.addEventListener = prevAdd;
    win.removeEventListener = prevRemove;
  }
});

test("approval auto-open and badge do not lag one poll when the summary is stale", async () => {
  resetMocks();
  // The summary poll is stale (no approvals yet) while the conversation detail already lists one.
  api.sessions = async () => ({
    items: [{ conversation_key: "chat:lag-1", title: "Lag chat", model: "local-claude" }],
    total: 1,
  });
  api.agentsSummary = async () => ({
    conversations: {
      "chat:lag-1": { running: 1, approvals: 0, pending_notices: 0, parent_turn_id: null, last_wake: null },
    },
  });
  api.conversationAgents = async () => ({
    agents: [
      {
        task_id: "task-lag-1",
        conversation_id: "delegate-lag-1",
        label: "lagging-reviewer",
        status: "running",
        started_at: new Date(Date.now() - 60_000).toISOString(),
        ended_at: null,
        tool: null,
        approvals: [{ request_id: "req-lag-1", title: "Run tests", tool_kind: "execute" }],
        delivered: false,
        error: null,
      },
    ],
    pending_notices: 0,
    chain: { count: 1, limit: 30, stopped: false },
    wake_error: null,
    parent_turn_id: null,
  });

  let cleanup = null;
  try {
    cleanup = await renderChat(main, { config, rest: ["chat:lag-1"] });
    await flush();

    const panel = findAgentsPanel(main);
    const toggle = findAgentsToggle(main);
    assert.equal(panel.hidden, false, "Panel must auto-open even when the summary poll has not caught up yet");
    assert.ok(toggle.className.includes("is-attention"), "Badge must show attention even when the summary is stale");
    assert.ok(panel.textContent.includes("Allow once"), "Approval card must be visible in the auto-opened panel");
  } finally {
    cleanup?.();
  }
});

test("turnStore completed open-conversation turn triggers reload instead of empty response, and agentsSync reloads finished wake once", async () => {
  resetMocks();
  let detailCalls = 0;
  let wakeFinished = false;

  api.sessionDetail = async () => {
    detailCalls += 1;
    return {
      title: "Wake chat",
      turns: wakeFinished
        ? [{ id: 10, prompt: "", response: "Wake reply text", model: "local-claude", turn_origin: "wake" }]
        : [],
    };
  };

  const cleanup = await renderChat(main, { config, rest: ["chat:wake-1"] });
  await flush();
  assert.equal(detailCalls, 1);

  // 1. Seed a completed non-live turn for the open conversation via syncActiveTurns
  wakeFinished = true;
  api.chatTurns = async () => ({
    turns: [{
      turn_id: "t-wake-done-1",
      conversation_key: "chat:wake-1",
      interaction_id: 10,
      status: "completed",
      last_seq: 3,
      pending_approvals: [],
    }],
  });
  await turnStore.syncActiveTurns();
  await flush();

  assert.equal(detailCalls, 2, "Completed turn in syncActiveTurns must reload history for open conversation");
  assert.ok(main.textContent.includes("Wake reply text"));
  assert.ok(!main.textContent.includes("(empty response)"), "Must never render (empty response) for wake turn");
  cleanup();

  // 2. agentsSync reloads once when last_wake finished between polls, then returns noop on subsequent polls
  resetMocks();
  let reloads = 0;
  const known = new Set();
  api.agentsSummary = async () => ({
    conversations: {
      "chat:wake-2": {
        running: 0,
        approvals: 0,
        pending_notices: 0,
        parent_turn_id: null,
        last_wake: { turn_id: "t-wake-missed", started_at: "2026-12-07T12:00:00Z" },
      },
    },
  });
  const sync = createAgentsSync({
    getConversationKey: () => "chat:wake-2",
    getKnownTurnIds: () => known,
    markTurnKnown: (id) => known.add(id),
    onReloadConversation: async () => { reloads += 1; return true; },
    isAlive: () => true,
    intervalMs: 60_000,
  });
  sync.start();
  await flush();
  assert.equal(reloads, 1);
  assert.equal(known.has("t-wake-missed"), true);

  sync.refreshNow();
  await flush();
  assert.equal(reloads, 1, "Same wake turn_id must not trigger a second reload");
  sync.cleanup();
});

test("chat hides notices from bubbles, attaches rewind to user bubble, shows live notice dividers, and clears temporary wake footer on send", async () => {
  resetMocks();
  const noticeXml = "<agent-notification>\n<task-id>t-1</task-id>\n<agent>writer</agent>\n<status>completed</status>\n<result>Done</result>\n</agent-notification>";
  api.sessionDetail = async () => ({
    title: "Notices chat",
    turns: [
      {
        id: 1,
        prompt: noticeXml,
        response: "Auto reply",
        model: "local-claude",
        status: "completed",
        metadata: {
          turn_origin: "wake",
          wake_notices: [{ task_id: "t-1", agent: "writer", status: "completed" }],
          messages: [{ role: "user", content: noticeXml }],
        },
      },
      {
        id: 2,
        prompt: `${noticeXml}\n\nOwner follow-up`,
        response: "Manual reply",
        model: "local-claude",
        status: "completed",
        metadata: {
          wake_notices: [{ task_id: "t-1", agent: "writer", status: "completed" }],
          messages: [{ role: "user", content: `${noticeXml}\n\nOwner follow-up` }],
        },
      },
    ],
  });
  api.conversationAgents = async () => ({
    agents: [],
    pending_notices: 1,
    chain: { count: 30, limit: 30, stopped: true },
    wake_error: null,
    parent_turn_id: null,
  });

  let ssePush;
  let sseClose;
  api.chatStream = async () => {
    const encoder = new TextEncoder();
    return new Response(new ReadableStream({
      start(controller) {
        ssePush = (text) => controller.enqueue(encoder.encode(text));
        sseClose = () => controller.close();
      },
    }), { status: 200, headers: { "x-kotoyose-turn-id": "t-send-1" } });
  };

  const cleanup = await renderChat(main, { config, rest: ["chat:notices-1"] });
  await flush();

  const dividers = main.all("div").filter((d) => d.className.includes("chat-notice-divider"));
  assert.equal(dividers.length, 3, "Must show wake divider, attached-send divider, and temporary paused footer");
  assert.ok(!main.textContent.includes("<agent-notification>"));
  assert.ok(dividers[2].className.includes("chat-notice-divider--status"));
  assert.match(dividers[2].textContent, /Reply to continue/i);

  // Rewind button must sit inside the user bubble, never on the divider
  const userBubbles = main.all("article").filter((a) => a.className.includes("chat-msg--user"));
  assert.equal(userBubbles.length, 1);
  assert.equal(userBubbles[0].all("button").filter((b) => b.className.includes("chat-rewind-action")).length, 1);
  assert.equal(dividers[0].all("button").length, 0);
  assert.equal(dividers[1].all("button").length, 0);

  // Sending a new message clears the temporary wake footer, and turn_started wake_notices adds a live divider
  const textarea = main.querySelector("textarea");
  textarea.value = "Next instruction";
  await textarea.fire("input");
  await main.all("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();

  const statusDividersAfterSend = main.all("div").filter((d) => d.className.includes("chat-notice-divider--status"));
  assert.equal(statusDividersAfterSend.length, 0, "Temporary wake footer must clear on owner send");

  ssePush(`id: 0\nevent: kotoyose\ndata: ${JSON.stringify({
    object: "kotoyose.event",
    kind: "turn_started",
    turn_id: "t-send-1",
    interaction_id: 3,
    turn_origin: null,
    wake_notices: [{ task_id: "t-2", agent: "reviewer", status: "completed" }],
  })}\n\n`);
  ssePush(`id: 1\ndata: ${JSON.stringify({ choices: [{ delta: { content: "All set" } }] })}\n\n`);
  ssePush("id: 2\ndata: [DONE]\n\n");
  sseClose();
  await flush();

  const dividersAfterTurn = main.all("div").filter((d) => d.className.includes("chat-notice-divider"));
  assert.ok(dividersAfterTurn.some((d) => d.textContent.includes("reviewer")), "Live turn_started must insert notice divider");
  cleanup();
});
