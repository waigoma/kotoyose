import assert from "node:assert/strict";
import { test as nodeTest } from "node:test";
import { withChatCatalog } from "./support/chat-catalog.mjs";
import { pathToFileURL } from "node:url";
import { join } from "node:path";
import { installFakeDom } from "./support/fake-dom.mjs";

installFakeDom();
globalThis.location = { hash: "#/chat", pathname: "/admin/ui", search: "", assign() {} };
const historyUrls = [];
globalThis.history = { replaceState(_s, _t, url) { historyUrls.push(url); } };

const consoleDir = process.argv[2] || join(process.cwd(), "assets/console");
const load = (mod) => import(pathToFileURL(join(consoleDir, "js", mod)));
const { api } = await load("core/api.js");
const { el } = await load("core/dom.js");
const { renderChat } = await load("pages/chat/index.js");
const { turnStore } = await load("pages/chat/turn-store.js");

const flush = () => new Promise((r) => setImmediate(r));
const main = el("main");
document.body.append(main);

const config = {
  aliases: {
    "local-claude": { connection: "r-claude", place: "local", cwd: "/tmp/ws" },
    "win-cursor": { connection: "r-cursor", place: "child:win", cwd_allowed_roots: ["D:\\Programming\\ai\\tmp"] },
  },
  connections: {
    "r-claude": { driver: "claude.agent-sdk" },
    "r-cursor": { driver: "cli.acp" },
  },
  pools: { "combo-1": { candidates: ["local-claude"] } },
};
const test = withChatCatalog(nodeTest, api, config);
const approvalCalls = [];
api.decideChatApproval = async (id, decision) => { approvalCalls.push([id, decision]); };

function createControlledSse(headers = new Map()) {
  const encoder = new TextEncoder();
  const queue = [];
  let waiting = null;
  let closed = false;
  const push = (text) => {
    if (closed) return;
    const bytes = encoder.encode(text);
    if (waiting) {
      const resolve = waiting;
      waiting = null;
      resolve({ done: false, value: bytes });
    } else {
      queue.push(bytes);
    }
  };
  const close = () => {
    closed = true;
    if (waiting) {
      const resolve = waiting;
      waiting = null;
      resolve({ done: true, value: undefined });
    }
  };
  const response = {
    headers,
    body: {
      getReader() {
        return {
          async read() {
            if (queue.length) return { done: false, value: queue.shift() };
            if (closed) return { done: true, value: undefined };
            return new Promise((resolve) => { waiting = resolve; });
          },
        };
      },
    },
  };
  return { response, push, close };
}

function resetChatMocks() {
  api.sessions = async () => ({ items: [], total: 0 });
  api.sessionDetail = async () => ({ title: "Chat", turns: [] });
  api.chatTurns = async () => ({ turns: [] });
  api.attachTurn = async () => createControlledSse().response;
  api.cancelTurn = async () => ({ cancelled: true });
  api.deleteSession = async () => null;
  api.putSessionSettings = async () => ({});
  api.handoffPreview = async () => ({ handoff_turns_included: 0, handoff_turns_total: 0, preview_bytes: 0, handoff_truncated: false });
}

test("navigation_does_not_abort_running_turn", async () => {
  resetChatMocks();
  const sse = createControlledSse(new Map([["x-kotoyose-turn-id", "turn-nav-1"]]));
  let capturedSignal = null;
  let capturedKey = null;
  api.chatStream = async (_body, opts) => {
    capturedSignal = opts?.signal || null;
    capturedKey = opts?.conversationKey || null;
    return sse.response;
  };
  const cleanup = await renderChat(main, { config, rest: [] });
  await flush();

  const ta = main.all("textarea")[0];
  ta.value = "Nav prompt";
  await ta.fire("input");
  await main.all("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();

  sse.push(`id: 0\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "turn_started", turn_id: "turn-nav-1", interaction_id: 901, conversation_key: capturedKey })}\n\n`);
  sse.push(`id: 1\ndata: ${JSON.stringify({ choices: [{ delta: { content: "Part 1" } }] })}\n\n`);
  await flush();
  assert.ok(main.textContent.includes("Part 1"));

  // Navigate away while turn is running
  cleanup();
  assert.equal(capturedSignal?.aborted, false, "Navigation must not abort the running turn");

  // Stream finishes in background
  sse.push(`id: 2\ndata: ${JSON.stringify({ choices: [{ delta: { content: " Part 2" } }] })}\n\n`);
  sse.push("id: 3\ndata: [DONE]\n\n");
  sse.close();
  await flush();

  // Reopen the conversation (even if sessionDetail has not cached it yet)
  api.sessionDetail = async () => ({ title: "Nav prompt", turns: [] });
  const cleanupReopen = await renderChat(main, { config, rest: [capturedKey] });
  await flush();
  assert.ok(main.textContent.includes("Part 1 Part 2"), "Completed background turn text must remain visible");
  cleanupReopen();
});

test("two_conversations_stream_in_parallel", async () => {
  resetChatMocks();
  const streams = new Map();
  const signals = [];
  api.chatStream = async (body, opts) => {
    const sse = createControlledSse(new Map([["x-kotoyose-turn-id", `t-${streams.size + 1}`]]));
    streams.set(opts.conversationKey, sse);
    signals.push(opts.signal);
    return sse.response;
  };

  const cleanup = await renderChat(main, { config, rest: [] });
  await flush();

  // Start stream A
  const ta1 = main.all("textarea")[0];
  ta1.value = "Prompt A";
  await ta1.fire("input");
  await main.all("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();
  const convA = [...streams.keys()][0];
  streams.get(convA).push(`id: 0\ndata: ${JSON.stringify({ choices: [{ delta: { content: "Alpha-1" } }] })}\n\n`);
  await flush();
  assert.ok(main.textContent.includes("Alpha-1"));

  // Click "+ New chat" without aborting stream A, then start stream B
  const newChatBtn = main.all("button").find((b) => b.textContent === "+ New chat");
  assert.ok(newChatBtn, "Missing + New chat button");
  globalThis.location.hash = "#/chat";
  await newChatBtn.fire("click");
  await flush();
  assert.equal(signals[0]?.aborted, false, "+ New chat must not abort stream A");

  const ta2 = main.all("textarea")[0];
  ta2.value = "Prompt B";
  await ta2.fire("input");
  await main.all("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();
  const convB = [...streams.keys()].find((k) => k !== convA);
  assert.ok(convB, "Expected a second conversation key for stream B");

  // Interleave chunks on both parallel streams
  streams.get(convB).push(`id: 0\ndata: ${JSON.stringify({ choices: [{ delta: { content: "Beta-1" } }] })}\n\n`);
  streams.get(convA).push(`id: 1\ndata: ${JSON.stringify({ choices: [{ delta: { content: " Alpha-2" } }] })}\n\n`);
  streams.get(convB).push(`id: 1\ndata: ${JSON.stringify({ choices: [{ delta: { content: " Beta-2" } }] })}\n\n`);
  await flush();

  assert.ok(main.textContent.includes("Beta-1 Beta-2"));
  assert.ok(!main.textContent.includes("Alpha-1"), "Active chat B must not render stream A");

  streams.get(convA).push("id: 2\ndata: [DONE]\n\n");
  streams.get(convA).close();
  streams.get(convB).push("id: 2\ndata: [DONE]\n\n");
  streams.get(convB).close();
  await flush();
  cleanup();

  // Reopen A to confirm it accumulated both chunks independently
  const cleanupA = await renderChat(main, { config, rest: [convA] });
  await flush();
  assert.ok(main.textContent.includes("Alpha-1 Alpha-2"));
  assert.ok(!main.textContent.includes("Beta-1"));
  cleanupA();
});

test("reopen_attaches_from_last_seq", async () => {
  resetChatMocks();
  api.sessionDetail = async () => ({
    title: "Reopen Chat",
    turns: [],
    settings: { cwd: "/repo", model: "claude/opus", reasoning_effort: "high" },
  });
  api.chatTurns = async () => ({
    turns: [
      { turn_id: "t-reopen", conversation_key: "chat:reopen", interaction_id: 55, model: "local-claude", status: "running", last_seq: 1, pending_approvals: [] },
    ],
  });
  const attachCalls = [];
  api.attachTurn = async (turnId, afterSeq, _signal) => {
    attachCalls.push({ turnId, afterSeq });
    const sse = createControlledSse();
    if (attachCalls.length === 1) {
      sse.push(`id: 0\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "run_target", model_ref: "claude/opus", connection: "cli", combo: null })}\n\n`);
      sse.push(`id: 1\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "turn_started", turn_id: "t-reopen", interaction_id: 55, conversation_key: "chat:reopen" })}\n\n`);
      sse.push(`id: 2\ndata: ${JSON.stringify({ choices: [{ delta: { content: "First " } }] })}\n\n`);
      sse.push(`id: 3\ndata: ${JSON.stringify({ choices: [{ delta: { content: "Second " } }] })}\n\n`);
      sse.close();
    } else {
      sse.push(`id: 3\ndata: ${JSON.stringify({ choices: [{ delta: { content: "Second " } }] })}\n\n`);
      sse.push(`id: 4\ndata: ${JSON.stringify({ choices: [{ delta: { content: "Third" } }] })}\n\n`);
      sse.push("id: 5\ndata: [DONE]\n\n");
      sse.close();
    }
    return sse.response;
  };

  api.componentsCatalog = async () => ({
    models: [{ model_ref: "claude/opus", provider: "claude", label: "Opus 5.5", efforts: ["high"], places: { local: { connection: "r-claude" } } }],
    places: [{ name: "local" }],
  });
  const cleanup = await renderChat(main, { config, rest: ["chat:reopen"] });
  await flush();
  await new Promise((r) => setTimeout(r, 20));
  await flush();

  assert.equal(attachCalls.length, 2, "Should reconnect after premature EOF");
  assert.deepEqual(attachCalls, [
    { turnId: "t-reopen", afterSeq: -1 },
    { turnId: "t-reopen", afterSeq: 3 },
  ]);
  assert.ok(main.textContent.includes("First Second Third"), `Unexpected text: ${main.textContent}`);
  assert.ok(!main.textContent.includes("Second Second"), "Duplicate seq must be ignored");
  assert.deepEqual(main.all("div").filter((d) => d.className.includes("chat-run-target")).map((d) => d.textContent), ["Opus 5.5"]);
  const header = main.all("header")[0];
  assert.ok(header.textContent.includes("/repo"), "Header must show saved cwd");
  assert.ok(header.textContent.includes("high"), "Header must show saved effort");
  cleanup();
});

test("stop_calls_cancel_endpoint", async () => {
  resetChatMocks();
  const sse = createControlledSse(new Map([["x-kotoyose-turn-id", "t-stop"]]));
  let signal = null;
  api.chatStream = async (_body, opts) => {
    signal = opts?.signal || null;
    return sse.response;
  };
  const cancelled = [];
  api.cancelTurn = async (turnId) => {
    cancelled.push(turnId);
    return { cancelled: true };
  };

  const cleanup = await renderChat(main, { config, rest: [] });
  await flush();

  const ta = main.all("textarea")[0];
  ta.value = "Stoppable";
  await ta.fire("input");
  await main.all("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();

  const stopBtn = main.all("button").find((b) => b.getAttribute("aria-label") === "Stop");
  assert.ok(stopBtn, "Expected Stop button while streaming");
  await main.all("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();

  assert.deepEqual(cancelled, ["t-stop"]);
  assert.equal(signal?.aborted, false, "Stop must cancel via endpoint, not abort fetch alone");

  sse.push(`id: 1\ndata: ${JSON.stringify({ error: { code: "cancelled", message: "Turn cancelled" } })}\n\n`);
  sse.push("id: 2\ndata: [DONE]\n\n");
  sse.close();
  await flush();
  cleanup();
});

test("sidebar_shows_running_and_approval_status", async () => {
  resetChatMocks();
  api.sessions = async () => ({
    items: [
      { conversation_key: "chat:s-run", title: "Running chat", model: "local-claude" },
      { conversation_key: "chat:s-app", title: "Approval chat", model: "local-claude" },
    ],
    total: 2,
  });
  const sseRun = createControlledSse();
  const sseApp = createControlledSse();
  api.chatTurns = async () => ({
    turns: [
      { turn_id: "t-run", conversation_key: "chat:s-run", status: "running", last_seq: 0, pending_approvals: [] },
      { turn_id: "t-app", conversation_key: "chat:s-app", status: "awaiting_approval", last_seq: 0, pending_approvals: [{ request_id: "r-1", tool_call_id: "tc-1", title: "Run cmd", tool_kind: "execute" }] },
    ],
  });
  api.attachTurn = async (turnId) => (turnId === "t-run" ? sseRun.response : sseApp.response);

  const cleanup = await renderChat(main, { config, rest: [] });
  await flush();

  const findRowDotClass = (key) => {
    const links = main.all("a").filter((a) => a.className === "chat-session-item");
    const row = links.find((a) => a.getAttribute("href")?.includes(encodeURIComponent(key)));
    const dotEl = row?.all("span").find((s) => s.className.startsWith("dot"));
    return dotEl?.className || null;
  };

  assert.equal(findRowDotClass("chat:s-run"), "dot ring-positive");
  assert.equal(findRowDotClass("chat:s-app"), "dot warning");

  // Running chat finishes while another chat (new chat) is open -> becomes done_unread
  sseRun.push(`id: 1\ndata: ${JSON.stringify({ choices: [{ delta: { content: "All done" } }] })}\n\n`);
  sseRun.push("id: 2\ndata: [DONE]\n\n");
  sseRun.close();
  await flush();

  assert.equal(findRowDotClass("chat:s-run"), "dot positive");

  sseApp.push("id: 1\ndata: [DONE]\n\n");
  sseApp.close();
  await flush();
  cleanup();
});

test("delete_session_confirms_and_calls_api", async () => {
  resetChatMocks();
  api.sessionDetail = async () => ({
    title: "Session to Delete",
    turns: [{ id: 10, prompt: "Hello", response: "Hi", model: "local-claude" }],
  });
  const deleted = [];
  api.deleteSession = async (key) => {
    deleted.push(key);
    return null;
  };

  const cleanup = await renderChat(main, { config, rest: ["chat:del-1"] });
  await flush();

  const header = main.all("header")[0];
  await header.all("button").find((b) => b.textContent === "⋯").fire("click");
  const delBtn = header.all("button").find((b) => b.textContent === "Delete");
  assert.ok(delBtn, "Missing Delete item in conversation menu");
  const pending = delBtn.fire("click");
  assert.equal(deleted.length, 0);
  await document.body.all("button").find((b) => b.textContent === "Confirm delete").fire("click");
  await pending;
  await flush();
  assert.deepEqual(deleted, ["chat:del-1"]);
  assert.ok(main.all("h1")[0].textContent.includes("New chat"));
  cleanup();
});

test("reopen_with_pending_and_decided_approvals_renders_one_live_card", async () => {
  resetChatMocks();
  api.sessionDetail = async () => ({ title: "Approval Reopen", turns: [] });
  api.chatTurns = async () => ({
    turns: [{
      turn_id: "t-app-reopen",
      conversation_key: "chat:app-reopen",
      status: "awaiting_approval",
      last_seq: 3,
      pending_approvals: [{ request_id: "req-pending", tool_call_id: "tc-2", title: "Run deploy", tool_kind: "execute" }],
    }],
  });
  api.attachTurn = async () => {
    const sse = createControlledSse();
    sse.push(`id: 0\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "permission_request", request_id: "req-decided", tool_call_id: "tc-1", title: "Old read", tool_kind: "read" })}\n\n`);
    sse.push(`id: 1\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "permission_request", request_id: "req-pending", tool_call_id: "tc-2", title: "Run deploy", tool_kind: "execute" })}\n\n`);
    return sse.response;
  };

  const cleanup = await renderChat(main, { config, rest: ["chat:app-reopen"] });
  await flush();

  const allowBtns = main.all("button").filter((b) => b.textContent === "Allow once");
  const rejectBtns = main.all("button").filter((b) => b.textContent === "Reject once");
  assert.equal(allowBtns.length, 1, "Only the live pending approval should render Allow once");
  assert.equal(rejectBtns.length, 1, "Only the live pending approval should render Reject once");
  assert.ok(main.textContent.includes("Old read"));
  assert.ok(main.textContent.includes("Run deploy"));
  const callsBefore = approvalCalls.length;
  const allowSession = main.all("button").find((b) => b.textContent === "Allow for this session");
  assert.ok(allowSession);
  await allowSession.fire("click");
  assert.deepEqual(approvalCalls.slice(callsBefore), [["req-pending", "allow_for_session"]]);
  cleanup();
});

test("stop_shows_stopping_state_prevents_duplicates_and_renders_calm_stopped", async () => {
  resetChatMocks();
  const sse = createControlledSse(new Map([["x-kotoyose-turn-id", "t-stop-ui"]]));
  api.chatStream = async () => sse.response;
  let resolveCancel;
  const cancelCalls = [];
  api.cancelTurn = (turnId) => {
    cancelCalls.push(turnId);
    return new Promise((resolve) => { resolveCancel = resolve; });
  };

  const cleanup = await renderChat(main, { config, rest: [] });
  await flush();

  const ta = main.all("textarea")[0];
  ta.value = "Cancel me";
  await ta.fire("input");
  const form = main.all("form").at(-1);
  await form.fire("submit", { preventDefault() {} });
  await flush();

  const sendBtn = form.all("button").find((b) => b.className.includes("chat-send-btn"));
  assert.equal(sendBtn.getAttribute("aria-label"), "Stop");
  assert.equal(sendBtn.disabled, false);

  await form.fire("submit", { preventDefault() {} });
  assert.equal(sendBtn.textContent, "■");
  assert.equal(sendBtn.disabled, true);

  assert.equal(sendBtn.getAttribute("aria-label"), "Stopping");
  assert.equal(sendBtn.getAttribute("title"), "Stopping");

  // Repeat submit while stopping must not fire another cancelTurn
  await form.fire("submit", { preventDefault() {} });
  assert.equal(cancelCalls.length, 1);

  resolveCancel({ cancelled: true });
  await flush();

  sse.push(`id: 1\ndata: ${JSON.stringify({ error: { code: "cancelled", message: "Turn cancelled" } })}\n\n`);
  sse.push("id: 2\ndata: [DONE]\n\n");
  sse.close();
  await flush();

  assert.ok(main.textContent.includes("Stopped"), "Cancelled turn should display calm Stopped text");
  assert.equal(main.all("p").filter((p) => p.className === "error").length, 0, "Cancelled turn must not render red error");
  cleanup();
});

test("sidebar_clears_stale_active_dot_preserves_focus_and_exposes_sr_status", async () => {
  resetChatMocks();
  api.sessions = async () => ({
    items: [
      { conversation_key: "chat:sb-1", title: "Live Chat", model: "local-claude", is_active: true },
      { conversation_key: "chat:sb-2", title: "Other Chat", model: "local-claude", live_status: "completed" },
    ],
    total: 2,
  });
  const sse = createControlledSse();
  api.chatTurns = async () => ({
    turns: [{ turn_id: "t-sb-1", conversation_key: "chat:sb-1", status: "running", last_seq: 0, pending_approvals: [] }],
  });
  api.attachTurn = async () => sse.response;

  const cleanup = await renderChat(main, { config, rest: ["chat:sb-1"] });
  await flush();

  const row1Running = main.all("a").find((a) => a.getAttribute("href")?.includes("chat%3Asb-1"));
  assert.ok(row1Running.textContent.includes("Running"), "Sidebar row must expose Running status text");

  const row2 = main.all("a").find((a) => a.getAttribute("href")?.includes("chat%3Asb-2"));
  assert.equal(row2.all("span").find((s) => s.className.startsWith("dot")), undefined, "Non-badge live_status completed must not render dot");
  row2.focus();
  assert.equal(document.activeElement, row2);

  // Finish live turn on the open conversation -> store marks it completed (not unread), sidebar must NOT resurrect stale is_active dot
  sse.push(`id: 1\ndata: ${JSON.stringify({ choices: [{ delta: { content: "Done" } }] })}\n\n`);
  sse.push("id: 2\ndata: [DONE]\n\n");
  sse.close();
  await flush();

  const row1 = main.all("a").find((a) => a.getAttribute("href")?.includes("chat%3Asb-1"));
  const row1Dot = row1.all("span").find((s) => s.className.startsWith("dot"));
  assert.equal(row1Dot, undefined, "Completed open chat must not keep stale is_active dot");
  const focusedRow2 = main.all("a").find((a) => a.getAttribute("href")?.includes("chat%3Asb-2"));
  assert.equal(document.activeElement, focusedRow2, "Sidebar re-render must preserve keyboard focus");
  cleanup();
});

test("subsequent_live_approval_after_chat_switch_renders_live_card", async () => {
  resetChatMocks();
  turnStore._resetForTest();
  const sse = createControlledSse(new Map([["x-kotoyose-turn-id", "t-sw-app"]]));
  let capturedKey = null;
  api.chatStream = async (_body, opts) => {
    capturedKey = opts.conversationKey;
    return sse.response;
  };
  api.decideChatApproval = async () => {};

  const cleanup1 = await renderChat(main, { config, rest: [] });
  await flush();
  const ta = main.all("textarea")[0];
  ta.value = "Approval flow";
  await ta.fire("input");
  await main.all("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();

  sse.push(`id: 0\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "permission_request", request_id: "req-1", tool_call_id: "tc-1", title: "Step 1 tool", tool_kind: "execute" })}\n\n`);
  await flush();
  assert.equal(turnStore.get(capturedKey).status, "awaiting_approval");

  // Navigate away and back (syncActiveTurns runs again with req-1 pending at last_seq: 0)
  cleanup1();
  api.sessionDetail = async () => ({ title: "Approval flow", turns: [] });
  api.chatTurns = async () => ({
    turns: [{
      turn_id: "t-sw-app",
      conversation_key: capturedKey,
      status: "awaiting_approval",
      last_seq: 0,
      pending_approvals: [{ request_id: "req-1", tool_call_id: "tc-1", title: "Step 1 tool", tool_kind: "execute" }],
    }],
  });

  const cleanup2 = await renderChat(main, { config, rest: [capturedKey] });
  await flush();

  // Decide req-1 via UI button
  const allow1 = main.all("button").find((b) => b.textContent === "Allow once");
  assert.ok(allow1, "Expected Allow once button for req-1");
  await allow1.fire("click");
  await flush();
  assert.equal(turnStore.get(capturedKey).status, "running");

  // New permission_request req-2 arrives at higher seq -> must render live card with Allow/Reject
  sse.push(`id: 1\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "permission_request", request_id: "req-2", tool_call_id: "tc-2", title: "Step 2 tool", tool_kind: "execute" })}\n\n`);
  await flush();

  assert.equal(turnStore.get(capturedKey).status, "awaiting_approval");
  const allowBtns = main.all("button").filter((b) => b.textContent === "Allow once");
  const rejectBtns = main.all("button").filter((b) => b.textContent === "Reject once");
  assert.equal(allowBtns.length, 1, "New req-2 must render live Allow once button");
  assert.equal(rejectBtns.length, 1, "New req-2 must render live Reject once button");
  assert.ok(main.textContent.includes("Step 2 tool"));

  sse.push("id: 2\ndata: [DONE]\n\n");
  sse.close();
  await flush();
  cleanup2();
  turnStore._resetForTest();
});

test("reopen_awaiting_approval_replay_no_notifications_preserves_status_and_card", async () => {
  resetChatMocks();
  turnStore._resetForTest();
  const prevNotification = globalThis.Notification;
  const shown = [];
  class FakeNotification {
    constructor(title, opts) { shown.push({ title, opts }); }
    static permission = "granted";
  }
  globalThis.Notification = FakeNotification;
  document.hidden = true;

  api.sessionDetail = async () => ({ title: "Reopen Awaiting", turns: [] });
  api.chatTurns = async () => ({
    turns: [{
      turn_id: "t-reopen-aw",
      conversation_key: "chat:reopen-aw",
      status: "awaiting_approval",
      last_seq: 3,
      pending_approvals: [{ request_id: "req-live", tool_call_id: "tc-2", title: "Live deploy", tool_kind: "execute" }],
    }],
  });
  api.attachTurn = async () => {
    const sse = createControlledSse();
    sse.push(`id: 0\ndata: ${JSON.stringify({ choices: [{ delta: { content: "Part A " } }] })}\n\n`);
    sse.push(`id: 1\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "permission_request", request_id: "req-old", tool_call_id: "tc-1", title: "Old read", tool_kind: "read" })}\n\n`);
    sse.push(`id: 2\ndata: ${JSON.stringify({ choices: [{ delta: { content: "Part B" } }] })}\n\n`);
    sse.push(`id: 3\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "permission_request", request_id: "req-live", tool_call_id: "tc-2", title: "Live deploy", tool_kind: "execute" })}\n\n`);
    return sse.response;
  };

  try {
    const cleanup = await renderChat(main, { config, rest: ["chat:reopen-aw"] });
    await flush();

    assert.equal(shown.length, 0, "Replaying [delta, req-old, delta, req-live] must emit zero notifications");
    assert.equal(turnStore.get("chat:reopen-aw").status, "awaiting_approval");
    assert.equal(main.all("button").filter((b) => b.textContent === "Allow once").length, 1);
    assert.equal(main.all("button").filter((b) => b.textContent === "Reject once").length, 1);
    assert.ok(main.textContent.includes("Part A Part B"));
    cleanup();
  } finally {
    document.hidden = false;
    globalThis.Notification = prevNotification;
    turnStore._resetForTest();
  }
});

test("historical_stopped_turn_renders_stopped_note_and_attachment_only_passes_title", async () => {
  resetChatMocks();
  turnStore._resetForTest();
  api.sessionDetail = async () => ({
    title: "Saved Attachment Chat",
    turns: [{ id: 1, prompt: "Look", response: "Partial output", model: "local-claude", status: "stopped" }],
  });

  const cleanup1 = await renderChat(main, { config, rest: ["chat:hist-stop"] });
  await flush();

  const stoppedNotes = main.all("p").filter((p) => p.className.includes("chat-stopped-note"));
  assert.equal(stoppedNotes.length, 1, "Historical stopped turn with partial text must render .chat-stopped-note");
  assert.equal(stoppedNotes[0].textContent, "Stopped");

  const sse = createControlledSse(new Map([["x-kotoyose-turn-id", "t-att-title"]]));
  api.chatStream = async () => sse.response;
  // Simulate attachment-only send on existing session with title
  const ta = main.all("textarea")[0];
  ta.value = "";
  const fileInput = main.all("input").find((i) => i.getAttribute("type") === "file");
  fileInput.files = [{ name: "notes.txt", type: "text/plain", size: 5, text: async () => "hello" }];
  await fileInput.fire("change");
  await flush();
  await main.all("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();

  assert.equal(turnStore.get("chat:hist-stop").title, "Saved Attachment Chat", "Attachment-only send must pass chat.sessionTitle to turnStore.start");
  sse.push("id: 0\ndata: [DONE]\n\n");
  sse.close();
  await flush();
  cleanup1();
  turnStore._resetForTest();
});


test("retrying Stop clears only the previous Stop error", async (t) => {
  resetChatMocks();
  const sse = createControlledSse(new Map([["x-kotoyose-turn-id", "t-stop-retry"]]));
  api.chatStream = async () => sse.response;
  api.cancelTurn = async () => { throw new Error("Stop failed"); };
  const cleanup = await renderChat(main, { config, rest: [] });
  t.after(() => { cleanup(); sse.close(); });

  const textarea = main.all("textarea")[0];
  textarea.value = "Cancel me";
  await textarea.fire("input");
  const form = main.all("form").at(-1);
  const submit = () => form.fire("submit", { preventDefault() {} });
  await submit();
  await flush();
  const errorArea = main.all("div").find((node) => node.className === "chat-error-area");
  const otherError = el("p", { class: "error" }, "Selection catalog unavailable");
  errorArea.append(otherError);

  await submit();
  await flush();
  assert.match(main.textContent, /Stop failed/);
  assert.ok(errorArea.contains(otherError));

  api.cancelTurn = async () => ({ cancelled: true });
  await submit();
  await flush();
  assert.doesNotMatch(main.textContent, /Stop failed/);
  assert.ok(errorArea.contains(otherError));
});
