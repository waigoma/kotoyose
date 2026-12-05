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

const composer = main.all("form").find((n) => n.className === "chat-composer");
const attachBtn = composer.all("button").find((n) => n.getAttribute("aria-label") === "Attach files");
assert.ok(attachBtn, "Missing accessible Attach files button");
assert.equal(attachBtn.getAttribute("aria-label"), "Attach files");
assert.equal(attachBtn.all("svg").length, 1);
assert.equal(attachBtn.getAttribute("title"), "Attach files");
const textarea = main.all("textarea")[0];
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
assert.ok(main.all("strong").some((n) => n.textContent === "world"));
assert.ok(main.textContent.includes("read README.md"));
assert.ok(main.textContent.includes("Native progress"));
assert.match(main.textContent, /3.*5/s);
const allowBtn = main.all("button").find((b) => b.textContent === "Allow once");
assert.ok(allowBtn, "Missing Allow once button");
await allowBtn.fire("click");
await flush();
assert.deepEqual(approvalCalls, [["req-42", "allow_once"]]);
cleanup1();

// 2. Imported session opens with fork banner & streams a fork
const forkRecord = { from: "Claude", to: "Codex", turns_included: 1, file: ".kotoyose/handoff/fork.md" };
let tailLoads = 0;
api.handoffTail = async () => {
  tailLoads++;
  return { tail: "Old context" };
};
api.sessionDetail = async (key) => key === "import:claude:abc" ? ({
  title: "Imported Session",
  custom_title: null,
  turns: [{ id: 7, prompt: "Old question", response: "Old answer", model: "local-claude" }],
}) : ({ title: "Fork", handoff: forkRecord,
  turns: [{ id: 8, prompt: "Continue this", response: "Done", model: "local-claude" }],
});
const forkPreviews = [];
api.handoffPreview = async (body) => (forkPreviews.push(body), {
  handoff_summary: "Old context",
  handoff_turns_included: 1,
  handoff_turns_total: 1,
  preview_bytes: 512,
  handoff_truncated: false,
  policy_blocked_reason: null,
});
const continueCalls = [];
api.continueSession = async (body) => { continueCalls.push(body); };

main.replaceChildren();
const cleanup2 = await renderChat(main, { config, rest: ["import:claude:abc", "claude", "abc"] });
await flush();
assert.ok(main.textContent.includes("Imported conversation"));
const sendBtn = main.all("button").find((b) => b.getAttribute("aria-label") === "Fork & send");
assert.ok(sendBtn, "Expected Fork & send button on imported session");
const ta2 = main.all("textarea")[0];
async function submitFork() {
  ta2.value = "Continue this";
  await ta2.fire("input");
  await main.all("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();
}
await submitFork();
assert.equal(continueCalls.length, 0);
assert.equal(streamCalls.length, 2);
assert.deepEqual(forkPreviews, Array(2).fill(forkPreviews[0]));
assert.equal(forkPreviews[0].source_conversation_key, "import:claude:abc");
const fork = streamCalls[1];
assert.match(fork.opts.conversationKey, /^chat:/);
assert.notEqual(fork.opts.conversationKey, streamCalls[0].opts.conversationKey);
assert.equal(fork.body.messages[0].content, "Continue this");
assert.deepEqual(fork.body.handoff, {
  source_session: "import:claude:abc", source_provider: "claude", source_runtime_session_id: "abc",
});
assert.ok(historyUrls.at(-1).endsWith(encodeURIComponent(fork.opts.conversationKey)));
assert.ok(main.textContent.includes("Continue this"));
assert.ok(!main.textContent.includes("Old context"));
assert.ok(main.all("button").some((b) => b.textContent === "Allow for this session"));
const divider = () => main.all("details").find((node) => node.className === "chat-handoff-divider");
assert.match(divider().textContent, /Claude → Codex · 1 turn carried/);
assert.equal(divider().all("span").find((n) => n.className === "chat-handoff-from")?.textContent, "Claude");
assert.equal(divider().all("span").find((n) => n.className === "chat-handoff-to")?.textContent, "Codex");
assert.equal(divider().all("span").find((n) => n.className === "chat-handoff-count")?.textContent, " · 1 turn carried");
assert.equal(divider().all("code").find((n) => n.textContent === ".kotoyose/handoff/fork.md")?.textContent, ".kotoyose/handoff/fork.md");
assert.equal(tailLoads, 0);
divider().open = true;
await divider().fire("toggle");
assert.equal(tailLoads, 1);
assert.ok(divider().textContent.includes("Old context"));
cleanup2();

main.replaceChildren();
const cleanupReloadedFork = await renderChat(main, { config, rest: [fork.opts.conversationKey] });
await flush();
assert.match(divider().textContent, /Claude → Codex · 1 turn carried/);
assert.equal(tailLoads, 1);
assert.ok(!divider().textContent.includes("Old context"));
const newChat = main.all("button").find((button) => button.textContent === "+ New chat");
await newChat.fire("click");
const resetPrompt = main.all("textarea")[0];
resetPrompt.value = "A new chat after the fork";
await resetPrompt.fire("input");
await main.all("form").at(-1).fire("submit", { preventDefault() {} });
await flush();
assert.equal(divider(), undefined);
assert.equal(tailLoads, 1);
streamCalls.pop();
cleanupReloadedFork();

main.replaceChildren();
api.sessionDetail = async () => ({
  turns: [{ id: 9, prompt: "Previous conversation:\nUser: Old\nAssistant: Yes\n\nNew request",
    response: "Done", model: "local-claude" }],
});
const cleanupLegacy = await renderChat(main, { config, rest: ["chat:legacy"] });
await flush();
assert.ok(divider().textContent.includes("User: Old"));
assert.ok(main.all("div").some((node) => node.className === "chat-msg-text" && node.textContent === "New request"));
assert.equal(tailLoads, 1);
cleanupLegacy();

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
const sidebarList = () => main.all("div").find((n) => n.className === "chat-sidebar-list");
const cleanup3 = await renderChat(main, { config, rest: ["chat:scroll-0"] });
const loadMore = main.all("button").find((n) => n.textContent.startsWith("Load more"));
await loadMore.fire("click");
assert.equal(sidebarList().all("a").length, 75);
sidebarList().scrollTop = 640;
await sidebarList().fire("scroll");
await sidebarList().all("a")[60].fire("click");
cleanup3();

let resolveSessions;
api.sessions = (limit, offset) => {
  sessionRequests.push([limit, offset]);
  return new Promise((resolve) => { resolveSessions = resolve; });
};
const frames = [];
globalThis.requestAnimationFrame = (callback) => { frames.push(callback); };
const navigating = renderChat(main, { config, rest: ["chat:scroll-60"] });
assert.equal(sidebarList().all("a").length, 75, "Cached list must render before refresh resolves");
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
assert.equal(sidebarList().all("a").length, 75);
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

async function runStreamFrames(frames, promptText = "Run") {
  resetChatMocks();
  turnStore._resetForTest();
  const sse = createControlledSse(new Map([["x-kotoyose-turn-id", `t-${Date.now()}`]]));
  api.chatStream = async () => sse.response;
  const cleanup = await renderChat(main, { config, rest: [] });
  await flush();
  const ta = main.all("textarea")[0];
  ta.value = promptText;
  await ta.fire("input");
  await main.all("form").at(-1).fire("submit", { preventDefault() {} });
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

  const rows = main.all("li").filter((li) => li.className.includes("chat-activity-item"));
  assert.equal(rows.length, 2, "tool_call_update must merge into its tool_call row keyed by id");
  assert.equal(rows.flatMap((li) => li.all("details")).length, 2, "Each tool row must be collapsible");
  assert.ok(rows[0].textContent.includes("$ cargo test --workspace"), "Execute input must render as shell line");
  assert.ok(rows[0].all("pre").some((p) => p.textContent.includes("test result: ok")), "Output text must render in <pre>");
  assert.ok(rows[0].textContent.includes("exit 0"), "Exit code must render when present");
  assert.ok(rows[1].all("div").some((d) => d.className.includes("diff-line--remove") && d.textContent.includes("old_line()")));
  assert.ok(rows[1].all("div").some((d) => d.className.includes("diff-line--add") && d.textContent.includes("new_line()")));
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
  await main.all("button").find((b) => b.className.includes("chat-events-toggle")).fire("click");
  await flush();
  const histRows = main.all("li").filter((li) => li.className.includes("chat-activity-item"));
  assert.equal(histRows.length, 1, "Historical tool_result must merge into tool_call by payload.id");
  assert.ok(histRows[0].textContent.includes('"path": "Cargo.toml"'), "Non-execute/edit input must render pretty JSON");
  assert.ok(histRows[0].all("pre").some((p) => p.textContent.includes("[package]")));
  cleanupHist();
  turnStore._resetForTest();
});

test("thinking_is_single_block", async () => {
  const cleanup = await runStreamFrames([
    { object: "kotoyose.event", kind: "thinking_delta", text: "First thought. " },
    { object: "kotoyose.event", kind: "thinking_delta", text: "Second thought." },
    { choices: [{ delta: { content: "Final answer" } }] },
  ], "Think first");

  const thinkingBlocks = main.all("details").filter((d) => d.className.includes("chat-thinking"));
  assert.equal(thinkingBlocks.length, 1, "Thinking must render as one collapsible block per turn");
  assert.equal(thinkingBlocks[0].querySelector("summary")?.textContent, "Thinking");
  assert.ok(thinkingBlocks[0].textContent.includes("First thought. Second thought."));
  assert.equal(main.all("li").filter((li) => li.className.includes("chat-activity-item")).length, 0);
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
  await main.all("button").find((b) => b.className.includes("chat-events-toggle")).fire("click");
  await flush();
  const histThinking = main.all("details").filter((d) => d.className.includes("chat-thinking") && !d.hidden);
  assert.equal(histThinking.length, 1, "Historical thinking_delta events must render as one collapsible block");
  assert.equal(histThinking[0].querySelector("summary")?.textContent, "Thinking");
  assert.ok(histThinking[0].textContent.includes("Hist A Hist B"));
  assert.equal(main.all("li").filter((li) => li.className.includes("chat-activity-item")).length, 0);
  cleanupHist();
  turnStore._resetForTest();
});

test("truncated_output_notice", async () => {
  const cleanup = await runStreamFrames([
    { object: "kotoyose.event", kind: "tool_call", id: "tc-trunc", name: "Bash", tool_kind: "execute", title: "Dump huge log", input: { command: "cat huge.log" } },
    { object: "kotoyose.event", kind: "tool_call_update", id: "tc-trunc", ok: true, summary: "Completed", output: { text: "partial output...", exit_code: 0, truncated: true } },
  ], "Truncate output");

  const rows = main.all("li").filter((li) => li.className.includes("chat-activity-item"));
  assert.equal(rows.length, 1);
  assert.match(rows[0].textContent, /truncated/i, "Truncated output must display a truncated notice");
  assert.ok(rows[0].all("div").some((d) => d.className.includes("notice")), "Truncated notice must use notice helper");
  cleanup();
  turnStore._resetForTest();
});

test("rewind_ui_confirm_context_and_divider", async () => {
  resetChatMocks();
  api.sessionDetail = async () => ({
    title: "Rewind Source",
    turns: [
      { id: 10, prompt: "First turn", response: "First answer", model: "local-claude" },
      { id: 11, prompt: "Second turn", response: "Second answer", model: "local-claude" },
    ],
  });
  const cleanup = await renderChat(main, { config, rest: ["chat:rewind-src"] });
  await flush();

  const rewindButtons = main.all("button").filter((b) => b.className.includes("chat-rewind-action"));
  assert.equal(rewindButtons.length, 2);
  assert.equal(rewindButtons[1].textContent, "↺");
  assert.equal(rewindButtons[1].getAttribute("aria-label"), "Rewind to before this message");
  assert.equal(rewindButtons[1].getAttribute("title"), "Rewind to before this message");

  // Escape cancels and leaves conversation untouched
  const pending = rewindButtons[1].fire("click");
  await flush();
  const dialog = () => document.body.all("div").find((n) => n.attributes.role === "alertdialog");
  assert.ok(dialog(), "Rewind confirm dialog must open");
  assert.equal(dialog().querySelector("h2")?.textContent, "Rewind to before this message?");
  assert.ok(dialog().all("span").some((n) => n.className === "confirm-dialog-note" && n.textContent.includes("file changes stay")));
  await dialog().fire("keydown", { key: "Escape", bubbles: true, preventDefault() {}, stopPropagation() {} });
  await flush();
  await pending;
  assert.equal(dialog(), undefined, "Escape cancels rewind confirm dialog");
  assert.equal(main.all("div").find((n) => n.className === "chat-rewind-context"), undefined);

  // Enter confirms and renders read-only context + rewind chapter-break divider
  const confirming = rewindButtons[1].fire("click");
  await flush();
  await dialog().fire("keydown", { key: "Enter", bubbles: true, preventDefault() {}, stopPropagation() {} });
  await confirming;
  await flush();

  const context = main.all("div").find((n) => n.className === "chat-rewind-context");
  assert.ok(context, "Kept turns render in .chat-rewind-context");
  assert.ok(context.textContent.includes("First turn"));
  assert.equal(main.all("textarea")[0].value, "Second turn");

  const rewindDivider = main.all("div").find((n) => n.className.includes("chat-handoff-divider--rewind"));
  assert.ok(rewindDivider, "Rewind divider variant renders");
  assert.ok(rewindDivider.all("span").some((n) => n.className === "chat-rewind-glyph" && n.textContent === "↺"));
  assert.ok(rewindDivider.all("span").some((n) => n.className === "chat-rewind-preview" && n.textContent === '"Second turn"'));
  assert.ok(rewindDivider.textContent.includes("1 turn kept"));

  cleanup();
  turnStore._resetForTest();
});

console.log("Console chat tests passed");
