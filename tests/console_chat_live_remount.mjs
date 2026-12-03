// Console Chat remount and live history reconciliation regression tests.

import assert from "node:assert/strict";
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
const { turnStore } = await load("pages/chat/turn-store.js");

const main = el("main");
document.body.append(main);

const config = {
  aliases: {
    "local-claude": { connection: "r-claude", place: "local", cwd: "/tmp/ws" },
    "harness-oneshot": { connection: "r-claude", place: "local", cwd: "/tmp/ws" },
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
  api.handoffPreview = async () => ({
    handoff_turns_included: 0,
    handoff_turns_total: 0,
    preview_bytes: 0,
    handoff_truncated: false,
  });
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

function assistantBubbleTexts(root) {
  return root
    .querySelectorAll("article")
    .filter((a) => a.className.includes("chat-msg--assistant"))
    .map((a) => a.querySelectorAll("div").find((d) => d.className.includes("chat-msg-bubble"))?.textContent ?? "");
}

function userBubbleTexts(root) {
  return root
    .querySelectorAll("article")
    .filter((a) => a.className.includes("chat-msg--user"))
    .map((a) => a.querySelectorAll("div").find((d) => d.className.includes("chat-msg-bubble"))?.textContent ?? "");
}

test("G7_remount_during_live_turn_renders_exactly_one_assistant_bubble_live_and_after_completion", async () => {
  resetMocks();
  const stream = createControlledStream("t-g7-1");
  let capturedKey = null;
  api.chatStream = async (_body, opts) => {
    capturedKey = opts.conversationKey;
    return stream.response;
  };
  const fetchedEventIds = [];
  api.interactionEvents = async (id) => {
    fetchedEventIds.push(id);
    return { items: [] };
  };

  // 1. Start a detached turn on a new conversation using a non-default alias
  const cleanup1 = await renderChat(main, { config, rest: [] });
  await flush();
  const engine = () => main.querySelectorAll("button").find((b) => b.getAttribute("data-selection") === "engine");
  await engine().fire("click");
  await main.querySelectorAll("button").find((b) => b.textContent === "harness-oneshot").fire("click");
  const ta = main.querySelectorAll("textarea")[0];
  ta.value = "Count from 1 to 20 and end with SMOKE-STREAM-OK.";
  await ta.fire("input");
  await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();

  stream.push({
    object: "kotoyose.event",
    kind: "turn_started",
    turn_id: "t-g7-1",
    interaction_id: 43,
    conversation_key: capturedKey,
  }, 0);
  stream.push({ choices: [{ delta: { content: "1234" } }] }, 1);
  await flush();

  assert.deepEqual(assistantBubbleTexts(main), ["1234"]);
  assert.deepEqual(userBubbleTexts(main), ["Count from 1 to 20 and end with SMOKE-STREAM-OK."]);

  // 2. Navigate away (e.g. to #/usage) while turn 43 is still running
  cleanup1();
  main.replaceChildren();

  // 3. Return to the conversation hash; GET /admin/sessions/{key} includes running interaction 43
  api.sessionDetail = async () => ({
    title: "Count from 1 to 20 and end with SMOKE-STREAM-OK.",
    turns: [{
      id: 43,
      prompt: "Count from 1 to 20 and end with SMOKE-STREAM-OK.",
      response: null,
      model: "harness-oneshot",
      status: "in_progress",
    }],
  });
  api.chatTurns = async () => ({
    turns: [{
      turn_id: "t-g7-1",
      conversation_key: capturedKey,
      interaction_id: 43,
      model: "harness-oneshot",
      status: "running",
      last_seq: 1,
      pending_approvals: [],
    }],
  });

  const cleanup2 = await renderChat(main, { config, rest: [capturedKey] });
  await flush();

  assert.deepEqual(
    assistantBubbleTexts(main),
    ["1234"],
    "Remount during live turn must show exactly one live assistant bubble and no (empty response) history bubble",
  );
  assert.deepEqual(
    userBubbleTexts(main),
    ["Count from 1 to 20 and end with SMOKE-STREAM-OK."],
    "Remount during live turn must not duplicate the user prompt bubble",
  );
  assert.equal(fetchedEventIds.includes(43), false, "Must not fetch incomplete events for a still-live interaction");

  assert.match(engine().textContent, /^harness-oneshot /, "Selected model must be preserved on remount");

  // 4. Turn continues streaming and completes
  stream.push({ choices: [{ delta: { content: "…SMOKE-STREAM-OK" } }] }, 2);
  stream.push("[DONE]", 3);
  stream.close();
  await flush();

  assert.deepEqual(
    assistantBubbleTexts(main),
    ["1234…SMOKE-STREAM-OK"],
    "After completion, exactly one assistant bubble must remain (no second bubble)",
  );
  assert.deepEqual(userBubbleTexts(main), ["Count from 1 to 20 and end with SMOKE-STREAM-OK."]);
  cleanup2();
  main.replaceChildren();

  // 5. Remount / reload after completion still shows exactly one bubble
  api.sessionDetail = async () => ({
    title: "Count from 1 to 20 and end with SMOKE-STREAM-OK.",
    turns: [{
      id: 43,
      prompt: "Count from 1 to 20 and end with SMOKE-STREAM-OK.",
      response: "1234…SMOKE-STREAM-OK",
      model: "harness-oneshot",
      status: "completed",
    }],
  });
  api.chatTurns = async () => ({ turns: [] });

  const cleanup3 = await renderChat(main, { config, rest: [capturedKey] });
  await flush();
  assert.deepEqual(assistantBubbleTexts(main), ["1234…SMOKE-STREAM-OK"]);
  assert.deepEqual(userBubbleTexts(main), ["Count from 1 to 20 and end with SMOKE-STREAM-OK."]);
  cleanup3();
});

test("G7_remount_during_second_live_turn_keeps_prior_history_and_one_live_bubble", async () => {
  resetMocks();
  const stream = createControlledStream("t-g7-2");
  api.chatStream = async () => stream.response;
  const fetchedEventIds = [];
  api.interactionEvents = async (id) => {
    fetchedEventIds.push(id);
    return { items: [] };
  };

  // Start with existing completed turn 42
  api.sessionDetail = async () => ({
    title: "Multi-turn chat",
    turns: [{
      id: 42,
      prompt: "First question",
      response: "First answer",
      model: "local-claude",
      status: "completed",
    }],
  });

  const cleanup1 = await renderChat(main, { config, rest: ["chat:g7-multi"] });
  await flush();
  assert.deepEqual(assistantBubbleTexts(main), ["First answer"]);

  // Send second turn
  const ta = main.querySelectorAll("textarea")[0];
  ta.value = "Second question";
  await ta.fire("input");
  await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();

  stream.push({
    object: "kotoyose.event",
    kind: "turn_started",
    turn_id: "t-g7-2",
    interaction_id: 44,
    conversation_key: "chat:g7-multi",
  }, 0);
  stream.push({ choices: [{ delta: { content: "Streaming second" } }] }, 1);
  await flush();

  // Navigate away and back while turn 44 is still running
  cleanup1();
  main.replaceChildren();
  fetchedEventIds.length = 0;

  api.sessionDetail = async () => ({
    title: "Multi-turn chat",
    turns: [
      { id: 42, prompt: "First question", response: "First answer", model: "local-claude", status: "completed" },
      { id: 44, prompt: "Second question", response: null, model: "local-claude", status: "in_progress" },
    ],
  });

  const cleanup2 = await renderChat(main, { config, rest: ["chat:g7-multi"] });
  await flush();

  assert.deepEqual(assistantBubbleTexts(main), ["First answer", "Streaming second"]);
  assert.deepEqual(userBubbleTexts(main), ["First question", "Second question"]);
  assert.deepEqual(fetchedEventIds, [42], "Must fetch events only for completed history turn 42, not live turn 44");

  stream.push({ choices: [{ delta: { content: " answer" } }] }, 2);
  stream.push("[DONE]", 3);
  stream.close();
  await flush();

  assert.deepEqual(assistantBubbleTexts(main), ["First answer", "Streaming second answer"]);
  cleanup2();
});

test("G7_reload_race_sessionDetail_before_syncActiveTurns_still_renders_one_bubble_and_keeps_prompt", async () => {
  resetMocks();
  const attachStream = createControlledStream("t-g7-reload");
  api.attachTurn = async () => attachStream.response;

  let resolveChatTurns;
  api.chatTurns = () => new Promise((resolve) => { resolveChatTurns = resolve; });
  api.sessionDetail = async () => ({
    title: "Reloaded live turn",
    turns: [{
      id: 77,
      prompt: "Prompt surviving reload",
      response: null,
      model: "local-claude",
      status: "in_progress",
    }],
  });

  const renderPromise = renderChat(main, { config, rest: ["chat:g7-reload"] });
  await flush();

  // Resolve chatTurns AFTER sessionDetail already resolved
  resolveChatTurns({
    turns: [{
      turn_id: "t-g7-reload",
      conversation_key: "chat:g7-reload",
      interaction_id: 77,
      model: "local-claude",
      status: "running",
      last_seq: 1,
      pending_approvals: [],
    }],
  });
  const cleanup = await renderPromise;
  await flush();

  attachStream.push({
    object: "kotoyose.event",
    kind: "turn_started",
    turn_id: "t-g7-reload",
    interaction_id: 77,
    conversation_key: "chat:g7-reload",
  }, 0);
  attachStream.push({ choices: [{ delta: { content: "Live after reload" } }] }, 1);
  await flush();

  assert.deepEqual(assistantBubbleTexts(main), ["Live after reload"]);
  assert.deepEqual(userBubbleTexts(main), ["Prompt surviving reload"]);

  attachStream.push("[DONE]", 2);
  attachStream.close();
  await flush();

  assert.deepEqual(assistantBubbleTexts(main), ["Live after reload"]);
  assert.deepEqual(userBubbleTexts(main), ["Prompt surviving reload"]);
  cleanup();
});

test("G7_late_live_turn_reconciles_already_rendered_history_bubble_and_stale_in_progress_snapshot", async () => {
  resetMocks();

  // Case A: sessionDetail resolves without status field; later syncActiveTurns attaches live turn for same interaction_id
  const attachStream = createControlledStream("t-g7-late");
  api.attachTurn = async () => attachStream.response;
  let resolveChatTurns;
  api.chatTurns = () => new Promise((resolve) => { resolveChatTurns = resolve; });
  api.sessionDetail = async () => ({
    title: "Late sync",
    turns: [{ id: 88, prompt: "Late sync prompt", response: "", model: "local-claude" }],
  });

  const renderPromise = renderChat(main, { config, rest: ["chat:g7-late"] });
  await flush();
  // At this moment sessionDetail already rendered turn 88 before chatTurns resolved
  resolveChatTurns({
    turns: [{
      turn_id: "t-g7-late",
      conversation_key: "chat:g7-late",
      interaction_id: 88,
      model: "local-claude",
      status: "running",
      last_seq: 0,
      pending_approvals: [],
    }],
  });
  const cleanupA = await renderPromise;
  await flush();

  attachStream.push({ choices: [{ delta: { content: "Reconciled live text" } }] }, 1);
  await flush();
  assert.deepEqual(assistantBubbleTexts(main), ["Reconciled live text"]);
  assert.deepEqual(userBubbleTexts(main), ["Late sync prompt"]);
  attachStream.push("[DONE]", 2);
  attachStream.close();
  await flush();
  assert.deepEqual(assistantBubbleTexts(main), ["Reconciled live text"]);
  cleanupA();
  main.replaceChildren();

  // Case B: turn finished in turnStore while sessionDetail still returned stale in_progress snapshot
  resetMocks();
  const fastStream = createControlledStream("t-g7-stale");
  let fastKey = null;
  api.chatStream = async (_body, opts) => {
    fastKey = opts.conversationKey;
    return fastStream.response;
  };
  const cleanupB1 = await renderChat(main, { config, rest: [] });
  await flush();
  const ta = main.querySelectorAll("textarea")[0];
  ta.value = "Fast turn";
  await ta.fire("input");
  await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();
  fastStream.push({ object: "kotoyose.event", kind: "turn_started", turn_id: "t-g7-stale", interaction_id: 99, conversation_key: fastKey }, 0);
  fastStream.push({ choices: [{ delta: { content: "Finished in flight" } }] }, 1);
  cleanupB1();
  main.replaceChildren();

  // Turn completes while away, but sessionDetail returns stale in_progress snapshot
  fastStream.push("[DONE]", 2);
  fastStream.close();
  await flush();

  api.sessionDetail = async () => ({
    title: "Fast turn",
    turns: [{ id: 99, prompt: "Fast turn", response: null, model: "local-claude", status: "in_progress" }],
  });
  const cleanupB2 = await renderChat(main, { config, rest: [fastKey] });
  await flush();

  assert.deepEqual(
    assistantBubbleTexts(main),
    ["Finished in flight"],
    "Stale in_progress detail snapshot must not replace completed in-memory turn with (empty response)",
  );
  assert.deepEqual(userBubbleTexts(main), ["Fast turn"]);
  cleanupB2();
});
