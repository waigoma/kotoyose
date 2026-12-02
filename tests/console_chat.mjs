import assert from "node:assert/strict";
import { test } from "node:test";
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

// Mock sessions & streaming SSE with tool event + permission_request + text delta
api.sessions = async () => ({
  items: [
    { conversation_key: "chat:existing", title: "Existing Chat", model: "local-claude", turn_count: 1, is_active: true },
  ],
  total: 1,
});
const approvalCalls = [];
api.decideChatApproval = async (id, decision) => { approvalCalls.push([id, decision]); };

const streamCalls = [];
api.chatStream = async (body, opts) => {
  streamCalls.push({ body, opts });
  const encoder = new TextEncoder();
  const chunks = [
    'data:{"choices":[{"delta":{"role":"assistant"}}]}\r\n\r\n',
    'event: kotoyose\r\ndata: {"kind":"tool_call","tool_call_id":"native","title":"Native progress"}\r\n\r\n',
    'data: {"choices":[],"usage":{"prompt_tokens":3,"completion_tokens":5}}\n\n',
    `data: ${JSON.stringify({ object: "kotoyose.event", kind: "tool_call", tool_call_id: "t1", tool_kind: "read", title: "read README.md", status: "in_progress" })}\n\n`,
    `data: ${JSON.stringify({ object: "kotoyose.event", kind: "permission_request", request_id: "req-42", tool_call_id: "t1", tool_kind: "execute", title: "Run tests" })}\n\n`,
    `data: ${JSON.stringify({ object: "kotoyose.event", kind: "tool_call_update", tool_call_id: "t1", status: "completed" })}\n\n`,
    `data: ${JSON.stringify({ choices: [{ delta: { content: "Hello **world**!" } }] })}\n\n`,
    "data: [DONE]\n\n",
  ].map((s) => encoder.encode(s));
  let idx = 0;
  return {
    headers: new Map([["x-session-event", "created"]]),
    body: {
      getReader() {
        return {
          async read() {
            if (idx >= chunks.length) return { done: true, value: undefined };
            return { done: false, value: chunks[idx++] };
          },
        };
      },
    },
  };
};

// 1. Render new chat, verify IME Enter does NOT submit, normal Enter DOES submit
const cleanup1 = await renderChat(main, { config, rest: [] });
await flush();

const composer = main.querySelectorAll("form").find((n) => n.className === "chat-composer");
const attachBtn = composer.querySelectorAll("button").find((n) => n.getAttribute("aria-label") === "Attach files");
assert.ok(attachBtn, "Missing accessible Attach files button");
assert.equal(attachBtn.getAttribute("aria-label"), "Attach files");
assert.equal(attachBtn.querySelectorAll("svg").length, 1);
assert.equal(attachBtn.getAttribute("title"), "Attach files");
assert.ok(composer.querySelectorAll("select").some((n) => n.className.includes("chat-model-select")));
assert.equal(main.querySelectorAll("header")[0].querySelectorAll("select").length, 0);
const optionsToggle = composer.querySelectorAll("button").find((n) => n.textContent === "Options");
const options = composer.children[0];
assert.equal(options.hidden, true);
await optionsToggle.fire("click");
assert.equal(options.hidden, false);
assert.equal(optionsToggle.getAttribute("aria-expanded"), "true");
await optionsToggle.fire("click");
assert.equal(options.hidden, true);

const textarea = main.querySelectorAll("textarea")[0];
assert.ok(textarea, "Missing chat textarea");
textarea.value = "Test prompt";
await textarea.fire("input");

// IME Enter must be ignored
await textarea.fire("keydown", { key: "Enter", shiftKey: false, isComposing: true, preventDefault() {} });
assert.equal(streamCalls.length, 0, "IME composition Enter must not submit");

// Normal Enter submits
await textarea.fire("keydown", { key: "Enter", shiftKey: false, isComposing: false, preventDefault() {} });
await flush();
assert.equal(streamCalls.length, 1);
assert.equal(streamCalls[0].body.model, "local-claude");
assert.equal(streamCalls[0].body.stream, true);
assert.ok(streamCalls[0].opts.conversationKey.startsWith("chat:"));
assert.ok(historyUrls.some((u) => u.startsWith("#/chat/chat%3A")));

// Verify markdown rendered + tool timeline + approval button works
assert.ok(main.textContent.includes("Hello world!"));
assert.ok(main.querySelectorAll("strong").some((n) => n.textContent === "world"));
assert.ok(main.textContent.includes("read README.md"));
assert.ok(main.textContent.includes("Native progress"));
assert.match(main.textContent, /3.*5/s);
const allowBtn = main.querySelectorAll("button").find((b) => b.textContent === "Allow once");
assert.ok(allowBtn, "Missing Allow once button");
await allowBtn.fire("click");
await flush();
assert.deepEqual(approvalCalls, [["req-42", "allow_once"]]);
cleanup1();

// 2. Imported session opens with fork banner & submits via continueSession
api.sessionDetail = async () => ({
  title: "Imported Session",
  custom_title: null,
  turns: [{ id: 7, prompt: "Old question", response: "Old answer", model: "local-claude" }],
});
api.handoffPreview = async () => ({
  handoff_turns_included: 1,
  handoff_turns_total: 1,
  preview_bytes: 512,
  handoff_truncated: false,
  policy_blocked_reason: null,
});
const continueCalls = [];
api.continueSession = async (body) => {
  continueCalls.push(body);
  return { conversation_key: "fork:new-1", response: "Forked reply" };
};

main.replaceChildren();
const cleanup2 = await renderChat(main, { config, rest: ["import:claude:abc", "claude", "abc"] });
await flush();
assert.ok(main.textContent.includes("Imported conversation"));
const sendBtn = main.querySelectorAll("button").find((b) => b.textContent === "Fork & Send");
assert.ok(sendBtn, "Expected Fork & Send button on imported session");
const ta2 = main.querySelectorAll("textarea")[0];
ta2.value = "Continue this";
await ta2.fire("input");
await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
await flush();
assert.equal(continueCalls.length, 1);
assert.equal(continueCalls[0].source_conversation_key, "import:claude:abc");
assert.equal(continueCalls[0].message, "Continue this");
assert.ok(main.textContent.includes("Forked reply"));
cleanup2();

// 3. Loaded-more sessions and scroll survive navigation before and after refresh.
const sessionItems = Array.from({ length: 75 }, (_, i) => ({
  conversation_key: `chat:scroll-${i}`, title: `Scroll chat ${i}`, model: "local-claude",
}));
const sessionRequests = [];
api.sessions = async (limit, offset) => {
  sessionRequests.push([limit, offset]);
  return { items: sessionItems.slice(offset, offset + limit), total: sessionItems.length };
};
api.sessionDetail = async () => ({ title: "Scroll chat", turns: [] });
const sidebarList = () => main.querySelectorAll("div").find((n) => n.className === "chat-sidebar-list");
const cleanup3 = await renderChat(main, { config, rest: ["chat:scroll-0"] });
const loadMore = main.querySelectorAll("button").find((n) => n.textContent.startsWith("Load more"));
await loadMore.fire("click");
assert.equal(sidebarList().children.length, 75);
sidebarList().scrollTop = 640;
await sidebarList().fire("scroll");
await sidebarList().children[60].fire("click");
cleanup3();

let resolveSessions;
api.sessions = (limit, offset) => {
  sessionRequests.push([limit, offset]);
  return new Promise((resolve) => { resolveSessions = resolve; });
};
const frames = [];
globalThis.requestAnimationFrame = (callback) => { frames.push(callback); };
const navigating = renderChat(main, { config, rest: ["chat:scroll-60"] });
assert.equal(sidebarList().children.length, 75, "Cached list must render before refresh resolves");
assert.equal(sidebarList().scrollTop, 640, "Navigation must immediately restore sidebar scroll");
assert.deepEqual(sessionRequests.at(-1), [75, 0], "Refresh must retain loaded-more sessions");
frames.splice(0).forEach((callback) => callback());
assert.equal(sidebarList().scrollTop, 640, "Animation frame must preserve restored scroll");
await flush();
assert.equal(sidebarList().scrollTop, 640, "Conversation detail rendering must preserve scroll");
sidebarList().scrollTop = 700;
await sidebarList().fire("scroll");
resolveSessions({ items: sessionItems, total: 75 });
const cleanup4 = await navigating;
assert.equal(sidebarList().scrollTop, 700, "Background refresh must preserve current scroll");
assert.equal(sidebarList().children.length, 75);
cleanup4();
delete globalThis.requestAnimationFrame;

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

  const ta = main.querySelectorAll("textarea")[0];
  ta.value = "Nav prompt";
  await ta.fire("input");
  await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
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
  const ta1 = main.querySelectorAll("textarea")[0];
  ta1.value = "Prompt A";
  await ta1.fire("input");
  await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();
  const convA = [...streams.keys()][0];
  streams.get(convA).push(`id: 0\ndata: ${JSON.stringify({ choices: [{ delta: { content: "Alpha-1" } }] })}\n\n`);
  await flush();
  assert.ok(main.textContent.includes("Alpha-1"));

  // Click "+ New chat" without aborting stream A, then start stream B
  const newChatBtn = main.querySelectorAll("button").find((b) => b.textContent === "+ New chat");
  assert.ok(newChatBtn, "Missing + New chat button");
  globalThis.location.hash = "#/chat";
  await newChatBtn.fire("click");
  await flush();
  assert.equal(signals[0]?.aborted, false, "+ New chat must not abort stream A");

  const ta2 = main.querySelectorAll("textarea")[0];
  ta2.value = "Prompt B";
  await ta2.fire("input");
  await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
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
    settings: { cwd: "/repo", reasoning_effort: "high" },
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
      sse.push(`id: 0\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "turn_started", turn_id: "t-reopen", interaction_id: 55, conversation_key: "chat:reopen" })}\n\n`);
      sse.push(`id: 1\ndata: ${JSON.stringify({ choices: [{ delta: { content: "First " } }] })}\n\n`);
      sse.push(`id: 2\ndata: ${JSON.stringify({ choices: [{ delta: { content: "Second " } }] })}\n\n`);
      sse.push(`data: ${JSON.stringify({ error: { code: "lagged", message: "subscriber lagged" } })}\n\n`);
      sse.close();
    } else {
      sse.push(`id: 2\ndata: ${JSON.stringify({ choices: [{ delta: { content: "Second " } }] })}\n\n`);
      sse.push(`id: 3\ndata: ${JSON.stringify({ choices: [{ delta: { content: "Third" } }] })}\n\n`);
      sse.push("id: 4\ndata: [DONE]\n\n");
      sse.close();
    }
    return sse.response;
  };

  const cleanup = await renderChat(main, { config, rest: ["chat:reopen"] });
  await flush();
  await new Promise((r) => setTimeout(r, 20));
  await flush();

  assert.equal(attachCalls.length, 2, "Should reconnect after lagged frame");
  assert.deepEqual(attachCalls, [
    { turnId: "t-reopen", afterSeq: -1 },
    { turnId: "t-reopen", afterSeq: 2 },
  ]);
  assert.ok(main.textContent.includes("First Second Third"), `Unexpected text: ${main.textContent}`);
  assert.ok(!main.textContent.includes("Second Second"), "Duplicate seq must be ignored");
  const header = main.querySelectorAll("header")[0];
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

  const ta = main.querySelectorAll("textarea")[0];
  ta.value = "Stoppable";
  await ta.fire("input");
  await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();

  const stopBtn = main.querySelectorAll("button").find((b) => b.textContent === "Stop");
  assert.ok(stopBtn, "Expected Stop button while streaming");
  await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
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
    const links = main.querySelectorAll("a").filter((a) => a.className === "chat-session-item");
    const row = links.find((a) => a.getAttribute("href")?.includes(encodeURIComponent(key)));
    const dotEl = row?.querySelectorAll("span").find((s) => s.className.startsWith("dot"));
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

  const header = main.querySelectorAll("header")[0];
  const delBtn = header.querySelectorAll("button").find((b) => b.textContent === "Delete");
  assert.ok(delBtn, "Missing Delete button in conversation header");

  // First click arms confirmButton without calling API
  await delBtn.fire("click");
  assert.equal(delBtn.textContent, "Confirm delete");
  assert.equal(deleted.length, 0);

  // Second click executes deleteSession and resets to New chat
  await delBtn.fire("click");
  await flush();
  assert.deepEqual(deleted, ["chat:del-1"]);
  assert.ok(main.querySelectorAll("h1")[0].textContent.includes("New chat"));
  cleanup();
});

test("two_sends_in_fresh_chat_preserve_first_turn", async () => {
  resetChatMocks();
  let turnNum = 0;
  api.chatStream = async (body, opts) => {
    const n = ++turnNum;
    const sse = createControlledSse(new Map([["x-kotoyose-turn-id", `t-multi-${n}`]]));
    sse.push(`id: 0\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "turn_started", turn_id: `t-multi-${n}`, interaction_id: 200 + n, conversation_key: opts.conversationKey })}\n\n`);
    sse.push(`id: 1\ndata: ${JSON.stringify({ choices: [{ delta: { content: `Reply ${n}` } }] })}\n\n`);
    sse.push("id: 2\ndata: [DONE]\n\n");
    sse.close();
    return sse.response;
  };

  const cleanup = await renderChat(main, { config, rest: [] });
  await flush();

  const ta = main.querySelectorAll("textarea")[0];
  ta.value = "First prompt";
  await ta.fire("input");
  await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();

  assert.ok(main.textContent.includes("First prompt"));
  assert.ok(main.textContent.includes("Reply 1"));

  ta.value = "Second prompt";
  await ta.fire("input");
  await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();

  assert.ok(main.textContent.includes("First prompt"), "First user prompt must stay on screen");
  assert.ok(main.textContent.includes("Reply 1"), "First assistant reply must stay on screen");
  assert.ok(main.textContent.includes("Second prompt"), "Second user prompt must appear");
  assert.ok(main.textContent.includes("Reply 2"), "Second assistant reply must appear");

  // Switching models after Turn 1/2 must trigger shouldForkOnSend -> "Fork & Send"
  const modelSelect = main.querySelectorAll("select").find((s) => s.className.includes("chat-model-select"));
  modelSelect.value = "win-cursor";
  await modelSelect.fire("change");
  await flush();
  const forkBtn = main.querySelectorAll("button").find((b) => b.className.includes("chat-send-btn"));
  assert.equal(forkBtn.textContent, "Fork & Send");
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

  const allowBtns = main.querySelectorAll("button").filter((b) => b.textContent === "Allow once");
  const rejectBtns = main.querySelectorAll("button").filter((b) => b.textContent === "Reject once");
  assert.equal(allowBtns.length, 1, "Only the live pending approval should render Allow once");
  assert.equal(rejectBtns.length, 1, "Only the live pending approval should render Reject once");
  assert.ok(main.textContent.includes("Old read"));
  assert.ok(main.textContent.includes("Run deploy"));
  cleanup();
});

test("browse_cwd_updates_header_and_surfaces_save_errors", async () => {
  resetChatMocks();
  api.sessionDetail = async () => ({ title: "Cwd Chat", turns: [], settings: { cwd: "/old", reasoning_effort: "" } });
  api.browse = async () => ({ current: "/new/repo", parent: "/new", directories: [], files: [], entries: [] });
  const savedSettings = [];
  let failSave = false;
  api.putSessionSettings = async (body) => {
    if (failSave) throw new Error("Invalid directory");
    savedSettings.push(body);
    return body;
  };

  const cleanup = await renderChat(main, { config, rest: ["chat:cwd-1"] });
  await flush();

  const optionsToggle = main.querySelectorAll("button").find((b) => b.textContent === "Options");
  await optionsToggle.fire("click");
  const browseBtn = main.querySelectorAll("button").find((b) => b.textContent === "Browse…");
  await browseBtn.fire("click");
  await flush();
  const chooseBtn = main.querySelectorAll("button").find((b) => b.textContent === "Choose this directory");
  await chooseBtn.fire("click");
  await flush();

  const header = main.querySelectorAll("header")[0];
  assert.ok(header.textContent.includes("/new/repo"), "Header must update when Browse picks cwd");
  assert.equal(savedSettings.length, 1);
  assert.equal(savedSettings[0].cwd, "/new/repo");

  failSave = true;
  const effortSelect = main.querySelectorAll("select").find((s) => s.getAttribute("aria-label") === "Reasoning effort");
  effortSelect.value = "high";
  await effortSelect.fire("change");
  await flush();
  assert.ok(main.textContent.includes("Invalid directory"), "Save error must be surfaced in errorArea");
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

  const ta = main.querySelectorAll("textarea")[0];
  ta.value = "Cancel me";
  await ta.fire("input");
  const form = main.querySelectorAll("form").at(-1);
  await form.fire("submit", { preventDefault() {} });
  await flush();

  const sendBtn = form.querySelectorAll("button").find((b) => b.className.includes("chat-send-btn"));
  assert.equal(sendBtn.textContent, "Stop");
  assert.equal(sendBtn.disabled, false);

  await form.fire("submit", { preventDefault() {} });
  assert.equal(sendBtn.textContent, "Stopping…");
  assert.equal(sendBtn.disabled, true);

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
  assert.equal(main.querySelectorAll("p").filter((p) => p.className === "error").length, 0, "Cancelled turn must not render red error");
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

  const row1Running = main.querySelectorAll("a").find((a) => a.getAttribute("href")?.includes("chat%3Asb-1"));
  assert.ok(row1Running.textContent.includes("Running"), "Sidebar row must expose Running status text");

  const row2 = main.querySelectorAll("a").find((a) => a.getAttribute("href")?.includes("chat%3Asb-2"));
  assert.equal(row2.querySelectorAll("span").find((s) => s.className.startsWith("dot")), undefined, "Non-badge live_status completed must not render dot");
  row2.focus();
  assert.equal(document.activeElement, row2);

  // Finish live turn on the open conversation -> store marks it completed (not unread), sidebar must NOT resurrect stale is_active dot
  sse.push(`id: 1\ndata: ${JSON.stringify({ choices: [{ delta: { content: "Done" } }] })}\n\n`);
  sse.push("id: 2\ndata: [DONE]\n\n");
  sse.close();
  await flush();

  const row1 = main.querySelectorAll("a").find((a) => a.getAttribute("href")?.includes("chat%3Asb-1"));
  const row1Dot = row1.querySelectorAll("span").find((s) => s.className.startsWith("dot"));
  assert.equal(row1Dot, undefined, "Completed open chat must not keep stale is_active dot");
  const focusedRow2 = main.querySelectorAll("a").find((a) => a.getAttribute("href")?.includes("chat%3Asb-2"));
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
  const ta = main.querySelectorAll("textarea")[0];
  ta.value = "Approval flow";
  await ta.fire("input");
  await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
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
  const allow1 = main.querySelectorAll("button").find((b) => b.textContent === "Allow once");
  assert.ok(allow1, "Expected Allow once button for req-1");
  await allow1.fire("click");
  await flush();
  assert.equal(turnStore.get(capturedKey).status, "running");

  // New permission_request req-2 arrives at higher seq -> must render live card with Allow/Reject
  sse.push(`id: 1\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "permission_request", request_id: "req-2", tool_call_id: "tc-2", title: "Step 2 tool", tool_kind: "execute" })}\n\n`);
  await flush();

  assert.equal(turnStore.get(capturedKey).status, "awaiting_approval");
  const allowBtns = main.querySelectorAll("button").filter((b) => b.textContent === "Allow once");
  const rejectBtns = main.querySelectorAll("button").filter((b) => b.textContent === "Reject once");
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
    assert.equal(main.querySelectorAll("button").filter((b) => b.textContent === "Allow once").length, 1);
    assert.equal(main.querySelectorAll("button").filter((b) => b.textContent === "Reject once").length, 1);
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

  const stoppedNotes = main.querySelectorAll("p").filter((p) => p.className.includes("chat-stopped-note"));
  assert.equal(stoppedNotes.length, 1, "Historical stopped turn with partial text must render .chat-stopped-note");
  assert.equal(stoppedNotes[0].textContent, "Stopped");

  const sse = createControlledSse(new Map([["x-kotoyose-turn-id", "t-att-title"]]));
  api.chatStream = async () => sse.response;
  // Simulate attachment-only send on existing session with title
  const ta = main.querySelectorAll("textarea")[0];
  ta.value = "";
  const fileInput = main.querySelectorAll("input").find((i) => i.getAttribute("type") === "file");
  fileInput.files = [{ name: "notes.txt", type: "text/plain", size: 5, text: async () => "hello" }];
  await fileInput.fire("change");
  await flush();
  await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();

  assert.equal(turnStore.get("chat:hist-stop").title, "Saved Attachment Chat", "Attachment-only send must pass chat.sessionTitle to turnStore.start");
  sse.push("id: 0\ndata: [DONE]\n\n");
  sse.close();
  await flush();
  cleanup1();
  turnStore._resetForTest();
});

async function runStreamFrames(frames, promptText = "Run") {
  resetChatMocks();
  turnStore._resetForTest();
  const sse = createControlledSse(new Map([["x-kotoyose-turn-id", `t-${Date.now()}`]]));
  api.chatStream = async () => sse.response;
  const cleanup = await renderChat(main, { config, rest: [] });
  await flush();
  const ta = main.querySelectorAll("textarea")[0];
  ta.value = promptText;
  await ta.fire("input");
  await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();
  frames.forEach((f, idx) => sse.push(`id: ${idx}\ndata: ${typeof f === "string" ? f : JSON.stringify(f)}\n\n`));
  sse.push(`id: ${frames.length}\ndata: [DONE]\n\n`);
  sse.close();
  await flush();
  return cleanup;
}

test("tool_update_merges_into_call_row", async () => {
  const cleanup = await runStreamFrames([
    { object: "kotoyose.event", kind: "tool_call", id: "tc-exec-1", name: "Bash", tool_kind: "execute", title: "Run tests", status: "in_progress", input: { command: "cargo test --workspace" } },
    { object: "kotoyose.event", kind: "tool_call_update", id: "tc-exec-1", ok: true, summary: "Tests passed", output: { text: "test result: ok", exit_code: 0 } },
    { object: "kotoyose.event", kind: "tool_call", id: "tc-edit-1", name: "Edit", tool_kind: "edit", title: "Edit main.rs", input: { path: "src/main.rs", old_text: "old_line()", new_text: "new_line()" } },
    { object: "kotoyose.event", kind: "tool_call_update", id: "tc-edit-1", ok: true, summary: "Updated src/main.rs", output: { diffs: [{ path: "src/main.rs", old_text: "old_line()", new_text: "new_line()" }] } },
    { choices: [{ delta: { content: "All done." } }] },
  ], "Run checks and edit");

  const rows = main.querySelectorAll("li").filter((li) => li.className.includes("chat-activity-item"));
  assert.equal(rows.length, 2, "tool_call_update must merge into its tool_call row keyed by id");
  assert.equal(rows.flatMap((li) => li.querySelectorAll("details")).length, 2, "Each tool row must be collapsible");
  assert.ok(rows[0].textContent.includes("$ cargo test --workspace"), "Execute input must render as shell line");
  assert.ok(rows[0].querySelectorAll("pre").some((p) => p.textContent.includes("test result: ok")), "Output text must render in <pre>");
  assert.ok(rows[0].textContent.includes("exit 0"), "Exit code must render when present");
  assert.ok(rows[1].querySelectorAll("div").some((d) => d.className.includes("diff-line--remove") && d.textContent.includes("old_line()")));
  assert.ok(rows[1].querySelectorAll("div").some((d) => d.className.includes("diff-line--add") && d.textContent.includes("new_line()")));
  cleanup();

  // Also verify historical path via GET /admin/interactions/{id}/events uses the same row builder
  resetChatMocks();
  api.sessionDetail = async () => ({ title: "History tools", turns: [{ id: 88, prompt: "Inspect", response: "Done", model: "local-claude" }] });
  api.interactionEvents = async () => ({
    items: [
      { seq: 0, kind: "tool_call", tool_name: "Read", payload: { type: "tool_call", id: "h-1", name: "Read", kind: "read", title: "Read Cargo.toml", status: "in_progress", input: { path: "Cargo.toml", limit: 20 } } },
      { seq: 1, kind: "tool_result", tool_name: "Read", summary: "Read 20 lines", payload: { type: "tool_result", id: "h-1", ok: true, summary: "Read 20 lines", output: { text: "[package]\nname = \"kotoyose\"" } } },
    ],
  });
  const cleanupHist = await renderChat(main, { config, rest: ["chat:hist-tools"] });
  await flush();
  await main.querySelectorAll("button").find((b) => b.className.includes("chat-events-toggle")).fire("click");
  await flush();
  const histRows = main.querySelectorAll("li").filter((li) => li.className.includes("chat-activity-item"));
  assert.equal(histRows.length, 1, "Historical tool_result must merge into tool_call by payload.id");
  assert.ok(histRows[0].textContent.includes('"path": "Cargo.toml"'), "Non-execute/edit input must render pretty JSON");
  assert.ok(histRows[0].querySelectorAll("pre").some((p) => p.textContent.includes("[package]")));
  cleanupHist();
  turnStore._resetForTest();
});

test("thinking_is_single_block", async () => {
  const cleanup = await runStreamFrames([
    { object: "kotoyose.event", kind: "thinking_delta", text: "First thought. " },
    { object: "kotoyose.event", kind: "thinking_delta", text: "Second thought." },
    { choices: [{ delta: { content: "Final answer" } }] },
  ], "Think first");

  const thinkingBlocks = main.querySelectorAll("details").filter((d) => d.className.includes("chat-thinking"));
  assert.equal(thinkingBlocks.length, 1, "Thinking must render as one collapsible block per turn");
  assert.equal(thinkingBlocks[0].querySelector("summary")?.textContent, "Thinking");
  assert.ok(thinkingBlocks[0].textContent.includes("First thought. Second thought."));
  assert.equal(main.querySelectorAll("li").filter((li) => li.className.includes("chat-activity-item")).length, 0);
  cleanup();

  // Also verify historical thinking_delta events collapse into a single Thinking block
  resetChatMocks();
  api.sessionDetail = async () => ({ title: "History thinking", turns: [{ id: 89, prompt: "Think", response: "Answer", model: "local-claude" }] });
  api.interactionEvents = async () => ({
    items: [
      { seq: 0, kind: "thinking_delta", payload: { type: "thinking_delta", text: "Hist A " } },
      { seq: 1, kind: "thinking_delta", payload: { type: "thinking_delta", text: "Hist B" } },
    ],
  });
  const cleanupHist = await renderChat(main, { config, rest: ["chat:hist-think"] });
  await flush();
  await main.querySelectorAll("button").find((b) => b.className.includes("chat-events-toggle")).fire("click");
  await flush();
  const histThinking = main.querySelectorAll("details").filter((d) => d.className.includes("chat-thinking") && !d.hidden);
  assert.equal(histThinking.length, 1, "Historical thinking_delta events must render as one collapsible block");
  assert.equal(histThinking[0].querySelector("summary")?.textContent, "Thinking");
  assert.ok(histThinking[0].textContent.includes("Hist A Hist B"));
  assert.equal(main.querySelectorAll("li").filter((li) => li.className.includes("chat-activity-item")).length, 0);
  cleanupHist();
  turnStore._resetForTest();
});

test("truncated_output_notice", async () => {
  const cleanup = await runStreamFrames([
    { object: "kotoyose.event", kind: "tool_call", id: "tc-trunc", name: "Bash", tool_kind: "execute", title: "Dump huge log", input: { command: "cat huge.log" } },
    { object: "kotoyose.event", kind: "tool_call_update", id: "tc-trunc", ok: true, summary: "Completed", output: { text: "partial output...", exit_code: 0, truncated: true } },
  ], "Truncate output");

  const rows = main.querySelectorAll("li").filter((li) => li.className.includes("chat-activity-item"));
  assert.equal(rows.length, 1);
  assert.match(rows[0].textContent, /truncated/i, "Truncated output must display a truncated notice");
  assert.ok(rows[0].querySelectorAll("div").some((d) => d.className.includes("notice")), "Truncated notice must use notice helper");
  cleanup();
  turnStore._resetForTest();
});

console.log("Console chat tests passed");
