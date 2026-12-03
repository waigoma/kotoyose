// Console Chat history, navigation, and session state regression tests.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test as nodeTest } from "node:test";
import { withChatCatalog } from "./support/chat-catalog.mjs";
import { pathToFileURL } from "node:url";
import { join } from "node:path";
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

const consoleDir = process.argv[2] || join(process.cwd(), "assets/console");
const load = (mod) => import(pathToFileURL(join(consoleDir, "js", mod)));
const { api } = await load("core/api.js");
const { el } = await load("core/dom.js");
const { renderChat } = await load("pages/chat/index.js");
const { turnStore, TURN_STATUS } = await load("pages/chat/turn-store.js");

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
  turnStore._resetForTest();
  api.sessions = async () => ({ items: [], total: 0 });
  api.sessionDetail = async () => ({ title: "Chat", turns: [] });
  api.interactionEvents = async () => ({ items: [] });
  api.chatTurns = async () => ({ turns: [] });
  api.handoffPreview = async () => ({ handoff_turns_included: 0, handoff_turns_total: 0, preview_bytes: 0, handoff_truncated: false });
}

function findTabs(root) {
  return root.querySelectorAll("button").filter((b) => b.getAttribute("role") === "tab");
}

function findPanels(root) {
  return root.querySelectorAll("div").filter((d) => d.getAttribute("role") === "tabpanel");
}

function makeSseResponse(chunks, headers = new Map()) {
  const encoder = new TextEncoder();
  let idx = 0;
  return {
    headers,
    body: {
      getReader() {
        return {
          async read() {
            if (idx >= chunks.length) return { done: true, value: undefined };
            const item = chunks[idx++];
            const value = item instanceof Uint8Array ? item : encoder.encode(item);
            return { done: false, value };
          },
          async cancel() {},
        };
      },
    },
  };
}

function createControlledStream(turnId) {
  const encoder = new TextEncoder();
  let controller;
  const response = new Response(new ReadableStream({
    start(c) { controller = c; },
  }), { status: 200, headers: { "x-kotoyose-turn-id": turnId } });
  return {
    response,
    push(frame, id) {
      const payload = typeof frame === "string" ? frame : JSON.stringify(frame);
      controller.enqueue(encoder.encode(`id: ${id}\ndata: ${payload}\n\n`));
    },
    close() { controller.close(); },
  };
}

test("G1_G2_trajectory_stopped_turn_is_calm_and_live_matches_history_rows", async () => {
  resetMocks();
  api.sessionDetail = async () => ({
    title: "Stopped trajectory",
    turns: [{
      id: 601,
      prompt: "Sleep 20",
      response: "",
      model: "local-claude",
      status: "failed",
      error_message: "turn cancelled",
    }],
  });
  api.interactionEvents = async () => ({
    items: [
      { seq: 0, kind: "tool_call", payload: { type: "tool_call", id: "s1", name: "Bash", kind: "execute", status: "in_progress", input: { command: "sleep 20" } } },
      { seq: 1, kind: "error", payload: { type: "error", code: "cancelled", message: "turn cancelled", retryable: false } },
    ],
  });

  const cleanup1 = await renderChat(main, { config, rest: ["chat:g1-stopped"] });
  await flush();
  await findTabs(main)[1].fire("click");
  await flush();

  const trajPanel1 = findPanels(main)[1];
  const rows1 = trajPanel1.querySelectorAll("button").filter((b) => b.className.includes("chat-traj-row"));
  assert.equal(rows1.length, 2);
  const stoppedRow = rows1[1];
  assert.equal(stoppedRow.className.includes("is-error"), false, "Stopped trajectory row must NOT have red is-error class");
  assert.ok(stoppedRow.textContent.includes("stopped"), `Expected 'stopped' kind in '${stoppedRow.textContent}'`);
  assert.ok(stoppedRow.textContent.includes("Stopped"), `Expected 'Stopped' title in '${stoppedRow.textContent}'`);
  assert.equal(stoppedRow.textContent.includes("turn cancelled"), false, "Cancelled error must map to Stopped, not raw 'turn cancelled'");
  assert.equal(stoppedRow.querySelectorAll("span").some((s) => s.className.includes("negative")), false, "Stopped row must not have a red dot");

  await stoppedRow.fire("click");
  await flush();
  const inspector1 = trajPanel1.querySelectorAll("aside")[0];
  assert.equal(inspector1.querySelectorAll("p").some((p) => p.className.includes("error")), false, "Stopped inspector must not render red error line");
  cleanup1();

  // G2: same event sequence gives identical Trajectory rows live vs history
  resetMocks();
  const stream = createControlledStream("t-g2-eq");
  api.chatStream = async () => stream.response;
  const cleanup2 = await renderChat(main, { config, rest: [] });
  await flush();
  const ta = main.querySelectorAll("textarea")[0];
  ta.value = "Compare live and history";
  await ta.fire("input");
  await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();
  stream.push({ object: "kotoyose.event", kind: "turn_started", turn_id: "t-g2-eq", interaction_id: 602, context_breakdown: { system_prompt_tokens: 50 } }, 0);
  stream.push({ object: "kotoyose.event", kind: "tool_call", id: "eq-1", name: "Read", tool_kind: "read", title: "Read", input: { file_path: "notes.txt" } }, 1);
  stream.push({ object: "kotoyose.event", kind: "tool_result", id: "eq-1", ok: true, summary: "done" }, 2);
  stream.push({ object: "kotoyose.event", kind: "usage", prompt_tokens: 6, completion_tokens: 12, context_tokens: 100 }, 3);
  stream.push({ choices: [{ delta: { content: "Hi" } }] }, 4);
  stream.push("[DONE]", 5);
  stream.close();
  await flush();

  await findTabs(main)[1].fire("click");
  await flush();
  const liveRowTexts = findPanels(main)[1]
    .querySelectorAll("button")
    .filter((b) => b.className.includes("chat-traj-row"))
    .map((b) => b.textContent);
  cleanup2();

  resetMocks();
  api.sessionDetail = async () => ({
    title: "Compare live and history",
    turns: [{ id: 602, prompt: "Compare live and history", response: "Hi", model: "local-claude", tokens_in: 6, tokens_out: 12 }],
  });
  api.interactionEvents = async () => ({
    items: [
      { seq: 0, kind: "tool_call", payload: { type: "tool_call", id: "eq-1", name: "Read", kind: "read", title: "Read", input: { file_path: "notes.txt" } } },
      { seq: 1, kind: "tool_result", payload: { type: "tool_result", id: "eq-1", is_error: false, summary: "done" } },
      { seq: 2, kind: "text_delta", payload: { type: "text_delta", text: "Hi" } },
      { seq: 3, kind: "usage", payload: { type: "usage", prompt_tokens: 6, completion_tokens: 12, context_tokens: 100 } },
      { seq: 4, kind: "done", payload: { type: "done", finish_reason: "stop" } },
    ],
  });
  const cleanup3 = await renderChat(main, { config, rest: ["chat:g2-hist"] });
  await flush();
  await findTabs(main)[1].fire("click");
  await flush();
  const histRowTexts = findPanels(main)[1]
    .querySelectorAll("button")
    .filter((b) => b.className.includes("chat-traj-row"))
    .map((b) => b.textContent);
  assert.deepEqual(liveRowTexts, histRowTexts, "Live and history Trajectory rows must be identical");
  assert.equal(liveRowTexts.some((t) => t.includes("turn_started") || t.includes("done")), false);
  cleanup3();
});

test("G3_turnStore_uses_error_code_and_skips_interaction_fetch_for_deleted_keys", async () => {
  resetMocks();
  const prevInteraction = api.interaction;
  const fetchedIds = [];

  api.interaction = async (id) => {
    fetchedIds.push(id);
    return { id, status: "failed", error_message: "turn cancelled" };
  };
  api.chatTurns = async () => ({
    turns: [
      {
        turn_id: "t-cancelled-list",
        conversation_key: "chat:cancelled-list",
        interaction_id: 401,
        status: "failed",
        error_code: "cancelled",
        last_seq: 1,
        pending_approvals: [],
      },
      {
        turn_id: "t-failed-code",
        conversation_key: "chat:failed-code",
        interaction_id: 402,
        status: "failed",
        error_code: "rate_limited",
        last_seq: 1,
        pending_approvals: [],
      },
      {
        turn_id: "t-deleted-legacy",
        conversation_key: "chat:deleted-conv",
        interaction_id: 403,
        status: "failed",
        last_seq: 1,
        pending_approvals: [],
      },
      {
        turn_id: "t-alive-legacy",
        conversation_key: "chat:alive-conv",
        interaction_id: 404,
        status: "failed",
        last_seq: 1,
        pending_approvals: [],
      },
    ],
  });

  try {
    await turnStore.syncActiveTurns({
      knownSessionKeys: new Set(["chat:cancelled-list", "chat:failed-code", "chat:alive-conv"]),
    });
    await flush();

    assert.equal(turnStore.get("chat:cancelled-list")?.status, TURN_STATUS.STOPPED);
    assert.equal(turnStore.statuses().has("chat:cancelled-list"), false);
    assert.equal(turnStore.get("chat:failed-code")?.status, TURN_STATUS.FAILED);
    assert.equal(fetchedIds.includes(403), false, "Deleted conversation key must not trigger api.interaction fetch");
    assert.deepEqual(fetchedIds, []);
    assert.equal(turnStore.get("chat:alive-conv")?.status, TURN_STATUS.FAILED);

    // Full page load skips /admin/interactions/{id} when key is absent from sessions list
    resetMocks();
    fetchedIds.length = 0;
    api.interaction = async (id) => {
      fetchedIds.push(id);
      throw Object.assign(new Error("Not found"), { status: 404 });
    };
    api.sessions = async () => ({
      items: [{ conversation_key: "chat:existing", title: "Existing", model: "local-claude" }],
      total: 1,
    });
    api.chatTurns = async () => ({
      turns: [{
        turn_id: "t-del-1",
        conversation_key: "chat:deleted-after-reload",
        interaction_id: 999,
        status: "failed",
        last_seq: 1,
        pending_approvals: [],
      }],
    });
    const cleanup = await renderChat(main, { config, rest: [] });
    await flush();
    assert.deepEqual(fetchedIds, [], "Page load must not fetch /admin/interactions/{id} for deleted conversation");
    cleanup();
  } finally {
    api.interaction = prevInteraction;
  }
});

test("G4_turn_finished_while_open_and_visible_persists_read_state_across_reload", async () => {
  resetMocks();
  let streamIdx = 0;
  const turnIds = ["t-open-read", "t-bg-unread", "t-bg-then-opened"];
  api.chatStream = async () => {
    const tid = turnIds[streamIdx++];
    return makeSseResponse([
      `id: 0\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "turn_started", turn_id: tid })}\n\n`,
      `id: 1\ndata: ${JSON.stringify({ choices: [{ delta: { content: "ok" } }] })}\n\n`,
      "id: 2\ndata: [DONE]\n\n",
    ], new Map([["x-kotoyose-turn-id", tid]]));
  };

  // 1. chat:a finishes while open & visible -> read and persisted
  turnStore.setOpenConversation("chat:a");
  turnStore.start({ conversationKey: "chat:a", body: { model: "local-claude", stream: true, messages: [] } });
  await flush();
  assert.equal(turnStore.statuses().has("chat:a"), false);

  // 2. chat:b finishes in background -> unread, NOT persisted
  turnStore.start({ conversationKey: "chat:b", body: { model: "local-claude", stream: true, messages: [] } });
  await flush();
  assert.equal(turnStore.statuses().get("chat:b"), TURN_STATUS.DONE_UNREAD);

  // 3. chat:c finishes in background, then opened -> read and persisted
  turnStore.start({ conversationKey: "chat:c", body: { model: "local-claude", stream: true, messages: [] } });
  await flush();
  assert.equal(turnStore.statuses().get("chat:c"), TURN_STATUS.DONE_UNREAD);
  turnStore.setOpenConversation("chat:c");
  assert.equal(turnStore.statuses().has("chat:c"), false);

  // Simulate full reload onto chat:other (keep sessionStorage, reset in-memory turnStore)
  turnStore._resetForTest();
  api.sessions = async () => ({
    items: [
      { conversation_key: "chat:other", title: "Other chat", model: "local-claude" },
      { conversation_key: "chat:a", title: "Reply with just: ok", model: "local-claude" },
      { conversation_key: "chat:b", title: "Background chat", model: "local-claude" },
      { conversation_key: "chat:c", title: "Opened later chat", model: "local-claude" },
    ],
    total: 4,
  });
  api.sessionDetail = async () => ({ title: "Other chat", turns: [] });
  api.chatTurns = async () => ({
    turns: [
      { turn_id: "t-open-read", conversation_key: "chat:a", status: "completed", last_seq: 2, pending_approvals: [] },
      { turn_id: "t-bg-unread", conversation_key: "chat:b", status: "completed", last_seq: 2, pending_approvals: [] },
      { turn_id: "t-bg-then-opened", conversation_key: "chat:c", status: "completed", last_seq: 2, pending_approvals: [] },
    ],
  });

  const cleanup = await renderChat(main, { config, rest: ["chat:other"] });
  await flush();

  assert.equal(turnStore.statuses().has("chat:a"), false, "Turn finished while open & visible must NOT become Unread after reload");
  assert.equal(turnStore.statuses().get("chat:b"), TURN_STATUS.DONE_UNREAD, "Turn finished in background must remain Unread after reload");
  assert.equal(turnStore.statuses().has("chat:c"), false, "Turn marked read before reload must NOT become Unread after reload");

  const linkFor = (label) => main.querySelectorAll("a")
    .find((a) => a.className.includes("chat-session-item") && a.textContent.includes(label));
  assert.equal(linkFor("Reply with just: ok")?.textContent.includes("Unread"), false);
  assert.equal(linkFor("Background chat")?.textContent.includes("Unread"), true);
  assert.equal(linkFor("Opened later chat")?.textContent.includes("Unread"), false);
  cleanup();
});

test("G5_reopened_conversation_scrolls_to_bottom_after_lazy_summaries_settle", async () => {
  resetMocks();
  const prevResizeObserver = globalThis.ResizeObserver;
  const observed = [];
  let triggerResize = null;
  globalThis.ResizeObserver = class FakeResizeObserver {
    constructor(cb) { triggerResize = cb; }
    observe(target) { observed.push(target); }
    disconnect() { triggerResize = null; }
  };

  try {
    const resolvers = new Map();
    api.sessionDetail = async () => ({
      title: "Long conversation",
      turns: [
        { id: 701, prompt: "Turn 1", response: "Reply 1", model: "local-claude" },
        { id: 702, prompt: "Turn 2", response: "Reply 2", model: "local-claude" },
        { id: 703, prompt: "Turn 3", response: "", model: "local-claude" },
      ],
    });
    api.interactionEvents = (id) => new Promise((resolve) => {
      resolvers.set(id, resolve);
    });

    const cleanup = await renderChat(main, { config, rest: ["chat:g5-scroll"] });
    await flush();

    const messagesEl = main.querySelectorAll("div").find((d) => d.className.includes("chat-messages"));
    const composerForm = main.querySelectorAll("form").find((f) => f.className.includes("chat-composer"));
    assert.ok(messagesEl);
    assert.ok(observed.includes(messagesEl) && observed.includes(composerForm), "ResizeObserver must watch both messages list and composer");

    // On a phone the list grows with its content and the page is the scroller.
    const last = messagesEl.children.at(-1);
    let scrollOptions;
    last.scrollIntoView = (options) => { scrollOptions = options; };
    Object.defineProperty(messagesEl, "lastElementChild", { value: last });
    messagesEl.scrollHeight = 850;
    messagesEl.clientHeight = 850;
    composerForm.offsetHeight = 80;
    triggerResize?.();
    assert.deepEqual(scrollOptions, { block: "end" });
    assert.equal(last.style.scrollMarginBottom, "80px");

    // Initial layout before lazy events settle: scrollHeight 850, clientHeight 459 -> max scrollTop = 391
    messagesEl.scrollHeight = 850;
    messagesEl.clientHeight = 459;
    messagesEl.scrollTop = 391;

    // Lazy events resolve and expand Activity summary bars (+80px -> scrollHeight 930, max scrollTop 471)
    messagesEl.scrollHeight = 930;
    resolvers.get(701)?.({
      items: [
        { seq: 0, kind: "tool_call", payload: { type: "tool_call", id: "g5-1", name: "Edit", kind: "edit", input: { file_path: "a.txt" } } },
        { seq: 1, kind: "tool_result", payload: { type: "tool_result", id: "g5-1", ok: true } },
      ],
    });
    resolvers.get(702)?.({
      items: [
        { seq: 0, kind: "tool_call", payload: { type: "tool_call", id: "g5-2", name: "Bash", kind: "execute", input: { command: "ls" } } },
        { seq: 1, kind: "tool_result", payload: { type: "tool_result", id: "g5-2", ok: false } },
      ],
    });
    await flush();

    assert.equal(messagesEl.scrollTop, 930 - 459, "Reopened conversation must scroll to bottom after lazy summaries hydrate");

    // Composer grows (shrinking messagesEl.clientHeight from 459 to 379) -> stays scrolled to bottom
    messagesEl.clientHeight = 379;
    triggerResize?.();
    assert.equal(messagesEl.scrollTop, 930 - 379, "Scroll must adjust for composer height changes while pinned");

    // If the user deliberately scrolls up, subsequent lazy hydration must NOT yank them back down
    messagesEl.scrollTop = 40;
    await messagesEl.fire("scroll");
    messagesEl.scrollHeight = 1020;
    resolvers.get(703)?.({ items: [] });
    await flush();
    assert.equal(messagesEl.scrollTop, 40, "User manual scroll-up must be respected");
    cleanup();
  } finally {
    globalThis.ResizeObserver = prevResizeObserver;
  }
});

test("R1_page_scroll_layout_only_follows_when_the_page_is_at_the_bottom", async () => {
  resetMocks();
  const prev = {
    ro: globalThis.ResizeObserver,
    doc: globalThis.document,
    add: globalThis.addEventListener,
    remove: globalThis.removeEventListener,
  };
  let triggerResize = null;
  const pageListeners = [];
  globalThis.ResizeObserver = class { constructor(cb) { triggerResize = cb; } observe() {} disconnect() {} };
  globalThis.addEventListener = (type, fn) => { if (type === "scroll") pageListeners.push(fn); };
  globalThis.removeEventListener = () => {};
  const page = { scrollHeight: 2000, clientHeight: 800, scrollTop: 1200 };
  globalThis.document = { ...(prev.doc || {}), scrollingElement: page };
  try {
    api.sessionDetail = async () => ({ title: "Phone", turns: [{ id: 801, prompt: "Hi", response: "Yo", model: "local-claude" }] });
    const cleanup = await renderChat(main, { config, rest: ["chat:r1-page"] });
    await flush();
    const messagesEl = main.querySelectorAll("div").find((d) => d.className.includes("chat-messages"));
    const last = messagesEl.children.at(-1);
    let scrolls = 0;
    last.scrollIntoView = () => { scrolls++; };
    Object.defineProperty(messagesEl, "lastElementChild", { value: last });
    messagesEl.scrollHeight = 2000;
    messagesEl.clientHeight = 2000;

    triggerResize?.();
    assert.equal(scrolls, 1, "page at the bottom follows growth");

    page.scrollTop = 300; // user scrolls up on the page
    pageListeners.forEach((fn) => fn());
    triggerResize?.();
    triggerResize?.();
    assert.equal(scrolls, 1, "resize must not move the page while the user is reading above");
    cleanup();
  } finally {
    globalThis.ResizeObserver = prev.ro;
    globalThis.document = prev.doc;
    globalThis.addEventListener = prev.add;
    globalThis.removeEventListener = prev.remove;
  }
});

test("G6_header_renders_identically_live_and_after_reload", async () => {
  resetMocks();
  const longPrompt = "Before acting, think it through carefully. Then do exactly this, each sentence as its own separate message: first write the sentence Starting now.";

  const stream = createControlledStream("t-g6-hdr");
  api.chatStream = async () => stream.response;
  api.componentsCatalog = async () => ({
    aliases: [{ name: "local-claude", driver: "claude.agent-sdk" }],
    effort_steps: { "claude.agent-sdk": ["low", "high"] },
  });
  const cleanupLive = await renderChat(main, { config, rest: [] });
  await flush();

  const engine = main.querySelectorAll("button").find((b) => b.getAttribute("data-selection") === "engine");
  await engine.fire("click");
  await main.querySelectorAll("button").find((b) => b.textContent === "high").fire("click");
  const ta = main.querySelectorAll("textarea")[0];
  ta.value = longPrompt;
  await ta.fire("input");
  await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();

  const snapshotHeader = () => {
    const header = main.querySelectorAll("header").find((h) => h.className.includes("chat-header"));
    const title = header.querySelectorAll("h1")[0];
    const left = header.querySelectorAll("div").find((d) => d.className.includes("chat-header-left"));
    const right = header.querySelectorAll("div").find((d) => d.className.includes("chat-header-right"));
    const chips = header.querySelectorAll("span").filter((s) => s.className.includes("chip")).map((s) => s.textContent);
    return {
      titleText: title.textContent,
      titleClass: title.className,
      leftTags: left.children.map((c) => `${c.tag}:${c.className}:hidden=${c.hidden}`),
      rightTags: right.children.map((c) => `${c.tag}:${c.className}:hidden=${c.hidden}`),
      chips,
    };
  };
  const liveHeader = snapshotHeader();
  stream.push("[DONE]", 0);
  stream.close();
  await flush();
  cleanupLive();

  resetMocks();
  api.sessionDetail = async () => ({
    title: longPrompt.slice(0, 120),
    settings: { reasoning_effort: "high" },
    turns: [{ id: 801, prompt: longPrompt, response: "ok", model: "local-claude" }],
  });
  const cleanupReload = await renderChat(main, { config, rest: ["chat:g6-reload"] });
  await flush();
  const reloadHeader = snapshotHeader();
  cleanupReload();

  assert.deepEqual(liveHeader, reloadHeader, "Header title, chips, and structure must match live vs after reload");

  const chatCss = readFileSync(join(consoleDir, "css/pages/chat.css"), "utf8");
  assert.match(chatCss, /\.chat-title\s*\{[^}]*max-width:\s*38ch;/, ".chat-title must use a definite max-width so flexbox intrinsic sizing does not vary with string length");
  assert.match(chatCss, /\.chat-header-settings\[hidden\]\s*\{\s*display:\s*none;\s*\}/, "Hidden settings container must not occupy flex space");
});
