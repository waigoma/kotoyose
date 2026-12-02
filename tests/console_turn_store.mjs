import assert from "node:assert/strict";
import { test } from "node:test";
import { pathToFileURL } from "node:url";
import { join } from "node:path";

const consoleDir = process.argv[2] || join(process.cwd(), "assets/console");
const load = (mod) => import(pathToFileURL(join(consoleDir, "js", mod)));

const { api } = await load("core/api.js");
const { parseSseBlock, createSseParser, readSseStream } = await load("pages/chat/sse.js");
const { notifications } = await load("pages/chat/notifications.js");
const { turnStore, TURN_STATUS, isLiveTurnStatus } = await load("pages/chat/turn-store.js");
const { createTurnRecord, applyTurnFrame, mergeApprovals } = await load("pages/chat/turn-reducer.js");

const flush = () => new Promise((resolve) => setImmediate(resolve));

function makeSseResponse(chunks, headers = new Map()) {
  const encoder = new TextEncoder();
  let idx = 0;
  let cancelled = false;
  return {
    headers,
    wasCancelled: () => cancelled,
    body: {
      getReader() {
        return {
          async read() {
            if (idx >= chunks.length) return { done: true, value: undefined };
            const item = chunks[idx++];
            if (item instanceof Error) throw item;
            const value = item instanceof Uint8Array ? item : encoder.encode(item);
            return { done: false, value };
          },
          async cancel() {
            cancelled = true;
          },
        };
      },
    },
  };
}

test("sse: parseSseBlock parses id (including 0), event, multiline data, ignores comments", () => {
  assert.equal(parseSseBlock(": keepalive\n\n"), null);
  assert.deepEqual(
    parseSseBlock("id: 0\nevent: kotoyose\ndata: line1\ndata: line2\r\n"),
    { id: 0, event: "kotoyose", data: "line1\nline2" },
  );
  assert.deepEqual(
    parseSseBlock("id: -1\ndata: [DONE]"),
    { id: -1, event: "", data: "[DONE]" },
  );
});

test("sse: createSseParser handles split CRLF boundaries, flush, and early stop", () => {
  const frames = [];
  const parser = createSseParser((frame) => {
    frames.push(frame);
    if (frame.id === 2) return false;
    return true;
  });
  parser.feed("id: 1\r\ndata: hello\r");
  assert.equal(frames.length, 0);
  parser.feed("\n\r\nid: 2\ndata: stop\n\nid: 3\ndata: ignored\n\n");
  assert.deepEqual(frames, [
    { id: 1, event: "", data: "hello" },
    { id: 2, event: "", data: "stop" },
  ]);

  const tailFrames = [];
  const tailParser = createSseParser((f) => tailFrames.push(f));
  tailParser.feed("id: 9\ndata: trailing");
  assert.equal(tailFrames.length, 0);
  tailParser.flush();
  assert.deepEqual(tailFrames, [{ id: 9, event: "", data: "trailing" }]);
});

test("sse: readSseStream decodes split UTF-8 and cancels reader on early stop", async () => {
  const bytes = new TextEncoder().encode("id: 0\ndata: こんにちは\n\nid: 1\ndata: next\n\n");
  const split = 14;
  const res = makeSseResponse([bytes.slice(0, split), bytes.slice(split)]);
  const frames = [];
  await readSseStream(res, (frame) => {
    frames.push(frame);
    return false;
  });
  assert.deepEqual(frames, [{ id: 0, event: "", data: "こんにちは" }]);
  assert.equal(res.wasCancelled(), true);
});

test("api: new turn & session endpoints and X-Kotoyose-Detach header", async () => {
  const calls = [];
  const prevFetch = globalThis.fetch;
  globalThis.fetch = async (url, init) => {
    calls.push({ url, init });
    return { status: 200, ok: true, text: async () => "{}" };
  };
  try {
    await api.chatStream({ model: "m", stream: true }, { conversationKey: "chat:1" });
    assert.equal(calls.at(-1).url, "/admin/chat/completions");
    assert.equal(calls.at(-1).init.method, "POST");
    assert.equal(calls.at(-1).init.headers["X-Kotoyose-Detach"], "1");
    assert.equal(calls.at(-1).init.headers["X-Conversation-Key"], "chat:1");

    await api.chatTurns();
    assert.equal(calls.at(-1).url, "/admin/chat/turns");
    assert.equal(calls.at(-1).init.method, "GET");

    const ac = new AbortController();
    await api.attachTurn("turn/1", 4, ac.signal);
    assert.equal(calls.at(-1).url, "/admin/chat/turns/turn%2F1/events?after_seq=4");
    assert.equal(calls.at(-1).init.method, "GET");
    assert.equal(calls.at(-1).init.signal, ac.signal);

    await api.cancelTurn("turn/1");
    assert.equal(calls.at(-1).url, "/admin/chat/turns/turn%2F1/cancel");
    assert.equal(calls.at(-1).init.method, "POST");

    await api.deleteSession("chat:a/b");
    assert.equal(calls.at(-1).url, "/admin/sessions/chat%3Aa%2Fb");
    assert.equal(calls.at(-1).init.method, "DELETE");

    await api.putSessionSettings({ conversation_key: "chat:1", cwd: "/ws", reasoning_effort: "high" });
    assert.equal(calls.at(-1).url, "/admin/sessions/settings");
    assert.equal(calls.at(-1).init.method, "PUT");
    assert.deepEqual(JSON.parse(calls.at(-1).init.body), { conversation_key: "chat:1", cwd: "/ws", reasoning_effort: "high" });
  } finally {
    globalThis.fetch = prevFetch;
  }
});

test("turnStore: start accumulates contextBreakdown, thinking, events, approvals, usage, and timestamps", async () => {
  turnStore._resetForTest();
  const prevStream = api.chatStream;
  const prevApprove = api.decideChatApproval;
  const approvalsSent = [];
  api.decideChatApproval = async (id, decision) => { approvalsSent.push([id, decision]); };

  let releaseSecondHalf;
  const secondHalf = new Promise((resolve) => { releaseSecondHalf = resolve; });
  const encoder = new TextEncoder();
  const part1 = [
    `id: 0\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "turn_started", turn_id: "t-1", interaction_id: 77, conversation_key: "chat:u1", context_breakdown: { system_prompt_tokens: 120, skills_tokens: 40, sandbox_tokens: 10, mcp_servers: ["fs"] } })}\n\n`,
    `id: 1\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "thinking_delta", text: "Plan step 1. " })}\n\n`,
    `id: 2\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "tool_call", id: "tc-1", tool_kind: "read", title: "Read file", status: "in_progress" })}\n\n`,
    `id: 3\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "permission_request", request_id: "req-1", tool_call_id: "tc-1", tool_kind: "execute", title: "Run build" })}\n\n`,
  ];
  const part2 = [
    `id: 4\ndata: ${JSON.stringify({ choices: [{ delta: { content: "Answer!" } }] })}\n\n`,
    `id: 5\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "usage", prompt_tokens: 10, completion_tokens: 20, context_tokens: 30, context_window: 1000 })}\n\n`,
    "id: 6\ndata: [DONE]\n\n",
  ];

  api.chatStream = async () => {
    let idx = 0;
    let phase = 1;
    return {
      headers: new Map([["x-kotoyose-turn-id", "t-1"], ["x-resolved-model", "claude-sonnet"]]),
      body: {
        getReader() {
          return {
            async read() {
              if (phase === 1) {
                if (idx < part1.length) return { done: false, value: encoder.encode(part1[idx++]) };
                phase = 2;
                idx = 0;
                await secondHalf;
              }
              if (idx < part2.length) return { done: false, value: encoder.encode(part2[idx++]) };
              return { done: true, value: undefined };
            },
          };
        },
      },
    };
  };

  try {
    turnStore.setOpenConversation("chat:u1");
    const rec = turnStore.start({ conversationKey: "chat:u1", body: { model: "local-claude", stream: true, messages: [] } });
    await flush();

    assert.equal(rec.turnId, "t-1");
    assert.equal(rec.interactionId, 77);
    assert.equal(rec.resolvedModel, "claude-sonnet");
    assert.deepEqual(rec.contextBreakdown, { system_prompt_tokens: 120, skills_tokens: 40, sandbox_tokens: 10, mcp_servers: ["fs"] });
    assert.equal(rec.thinking, "Plan step 1. ");
    assert.equal(rec.events.length, 1);
    assert.equal(rec.approvals.length, 1);
    assert.equal(rec.status, TURN_STATUS.AWAITING_APPROVAL);
    assert.equal(turnStore.statuses().get("chat:u1"), TURN_STATUS.AWAITING_APPROVAL);

    await turnStore.decideApproval("chat:u1", "req-1", "allow_once");
    assert.deepEqual(approvalsSent, [["req-1", "allow_once"]]);
    assert.equal(rec.status, TURN_STATUS.RUNNING);

    releaseSecondHalf();
    await flush();

    assert.equal(rec.text, "Answer!");
    assert.equal(rec.lastSeq, 6);
    assert.equal(rec.usage.prompt_tokens, 10);
    assert.equal(rec.usage.context_tokens, 30);
    assert.ok(typeof rec.firstTokenAt === "number");
    assert.ok(typeof rec.finishedAt === "number");
    assert.equal(rec.status, TURN_STATUS.COMPLETED);
    assert.equal(turnStore.statuses().has("chat:u1"), false, "Open visible conversation should not remain unread");
  } finally {
    api.chatStream = prevStream;
    api.decideChatApproval = prevApprove;
    turnStore._resetForTest();
  }
});

test("turnStore: reconnects on network drop from lastSeq and stops on 404", async () => {
  turnStore._resetForTest();
  const prevAttach = api.attachTurn;
  const calls = [];
  api.attachTurn = async (turnId, afterSeq) => {
    calls.push([turnId, afterSeq]);
    if (turnId === "t-gone") {
      throw Object.assign(new Error("Not found"), { status: 404 });
    }
    if (calls.length === 1) {
      return makeSseResponse([
        `id: 0\ndata: ${JSON.stringify({ choices: [{ delta: { content: "A" } }] })}\n\n`,
        new Error("network drop"),
      ]);
    }
    return makeSseResponse([
      `id: 0\ndata: ${JSON.stringify({ choices: [{ delta: { content: "A" } }] })}\n\n`,
      `id: 1\ndata: ${JSON.stringify({ choices: [{ delta: { content: "B" } }] })}\n\n`,
      "id: 2\ndata: [DONE]\n\n",
    ]);
  };

  try {
    const rec = turnStore.attach({ conversationKey: "chat:net", turnId: "t-net", afterSeq: -1 });
    await flush();
    await new Promise((r) => setTimeout(r, 20));
    await flush();
    assert.deepEqual(calls, [["t-net", -1], ["t-net", 0]]);
    assert.equal(rec.text, "AB");
    assert.equal(rec.status, TURN_STATUS.DONE_UNREAD);

    // 404 on attach marks failed and stops retrying
    calls.length = 0;
    const rec404 = turnStore.attach({ conversationKey: "chat:gone", turnId: "t-gone", afterSeq: -1 });
    await flush();
    assert.equal(calls.length, 1);
    assert.equal(rec404.status, TURN_STATUS.FAILED);
  } finally {
    api.attachTurn = prevAttach;
    turnStore._resetForTest();
  }
});

test("turnStore: stop queues cancel if turnId not yet known and fires once turnId arrives", async () => {
  turnStore._resetForTest();
  const prevStream = api.chatStream;
  const prevCancel = api.cancelTurn;
  const cancelled = [];
  let resolveHeaders;
  api.chatStream = () => new Promise((resolve) => { resolveHeaders = resolve; });
  api.cancelTurn = async (id) => { cancelled.push(id); return { cancelled: true }; };

  try {
    turnStore.start({ conversationKey: "chat:pending-stop", body: { model: "m", stream: true, messages: [] } });
    const stopResult = await turnStore.stop("chat:pending-stop");
    assert.equal(stopResult.pending, true);
    assert.equal(cancelled.length, 0);

    resolveHeaders(makeSseResponse([
      `id: 0\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "turn_started", turn_id: "t-late" })}\n\n`,
      `id: 1\ndata: ${JSON.stringify({ error: { code: "cancelled", message: "Cancelled" } })}\n\n`,
      "id: 2\ndata: [DONE]\n\n",
    ]));
    await flush();
    assert.deepEqual(cancelled, ["t-late"]);
  } finally {
    api.chatStream = prevStream;
    api.cancelTurn = prevCancel;
    turnStore._resetForTest();
  }
});

test("turnStore: markRead clears done_unread and failed badges; notifications fire only when backgrounded", async () => {
  turnStore._resetForTest();
  const prevStream = api.chatStream;
  const prevNotification = globalThis.Notification;
  const prevDoc = globalThis.document;

  const shown = [];
  let reqCount = 0;
  class FakeNotification {
    constructor(title, opts) {
      shown.push({ title, opts });
    }
    static permission = "default";
    static async requestPermission() {
      reqCount++;
      FakeNotification.permission = "granted";
      return "granted";
    }
  }
  globalThis.Notification = FakeNotification;
  globalThis.document = { hidden: false };

  api.chatStream = async () => makeSseResponse([
    `id: 0\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "permission_request", request_id: "r-n1", title: "Approve tool" })}\n\n`,
    `id: 1\ndata: ${JSON.stringify({ choices: [{ delta: { content: "Done!" } }] })}\n\n`,
    "id: 2\ndata: [DONE]\n\n",
  ]);

  try {
    // 1. Open and visible -> requests permission once, does NOT notify
    turnStore.setOpenConversation("chat:vis");
    turnStore.start({ conversationKey: "chat:vis", body: { model: "m", stream: true, messages: [] } });
    await flush();
    assert.equal(reqCount, 1);
    assert.equal(shown.length, 0);

    // 2. Hidden or different conversation open -> notifies on approval and completion, permission requested only once
    globalThis.document.hidden = true;
    turnStore.start({ conversationKey: "chat:bg", body: { model: "m", stream: true, messages: [] } });
    await flush();
    assert.equal(reqCount, 1);
    assert.equal(shown.length, 2);
    assert.equal(shown[0].title, "Approval required");
    assert.equal(shown[1].title, "Reply ready");
    assert.equal(turnStore.statuses().get("chat:bg"), TURN_STATUS.DONE_UNREAD);

    const statusEvents = [];
    const unsub = turnStore.onStatusChange((map) => statusEvents.push(new Map(map)));
    turnStore.markRead("chat:bg");
    unsub();
    assert.equal(turnStore.statuses().has("chat:bg"), false);
    assert.equal(statusEvents.length, 1);
  } finally {
    api.chatStream = prevStream;
    globalThis.Notification = prevNotification;
    globalThis.document = prevDoc;
    turnStore._resetForTest();
  }
});

test("turnStore: pending_approvals is authoritative on replay; decided request stays decided without notification", async () => {
  turnStore._resetForTest();
  const prevTurns = api.chatTurns;
  const prevAttach = api.attachTurn;
  const prevNotification = globalThis.Notification;
  const prevDoc = globalThis.document;

  const shown = [];
  class FakeNotification {
    constructor(title, opts) { shown.push({ title, opts }); }
    static permission = "granted";
  }
  globalThis.Notification = FakeNotification;
  globalThis.document = { hidden: true };

  api.chatTurns = async () => ({
    turns: [{
      turn_id: "t-app-mix",
      conversation_key: "chat:app-mix",
      status: "awaiting_approval",
      last_seq: 3,
      pending_approvals: [{ request_id: "req-live", tool_call_id: "tc-2", title: "Live tool", tool_kind: "execute" }],
    }],
  });
  api.attachTurn = async () => makeSseResponse([
    `id: 0\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "permission_request", request_id: "req-old", tool_call_id: "tc-1", title: "Old decided tool", tool_kind: "read" })}\n\n`,
    `id: 1\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "permission_request", request_id: "req-live", tool_call_id: "tc-2", title: "Live tool", tool_kind: "execute" })}\n\n`,
  ]);

  try {
    await turnStore.syncActiveTurns();
    await flush();
    const rec = turnStore.get("chat:app-mix");
    assert.equal(rec.approvals.length, 2);
    const oldReq = rec.approvals.find((a) => a.request_id === "req-old");
    const liveReq = rec.approvals.find((a) => a.request_id === "req-live");
    assert.ok(oldReq.decision, "Historical replayed request not in pending_approvals must be marked decided");
    assert.equal(liveReq.decision, null, "Pending request must stay pending");
    assert.equal(rec.status, TURN_STATUS.AWAITING_APPROVAL);
    assert.equal(shown.length, 0, "Replay of already-known approvals must not fire stale notifications");
  } finally {
    api.chatTurns = prevTurns;
    api.attachTurn = prevAttach;
    globalThis.Notification = prevNotification;
    globalThis.document = prevDoc;
    turnStore._resetForTest();
  }
});

async function runReconnectScenario(key, advancing, total) {
  turnStore._resetForTest();
  const previous = api.attachTurn;
  let attempts = 0;
  api.attachTurn = async (_turnId, afterSeq) => {
    const index = attempts++;
    if (index >= advancing) {
      assert.equal(afterSeq, advancing - 1);
      if (index >= total) return makeSseResponse([`id: ${advancing}\ndata: [DONE]\n\n`]);
      return makeSseResponse([]);
    }
    assert.equal(afterSeq, index - 1);
    return makeSseResponse([
      `id: ${index}\ndata: ${JSON.stringify({ choices: [{ delta: { content: String(index) } }] })}\n\n`,
    ]);
  };
  try {
    const finished = new Promise((resolve) => {
      const unsubscribe = turnStore.subscribe(key, (record) => {
        if (!isLiveTurnStatus(record.status)) {
          unsubscribe();
          resolve(record);
        }
      });
    });
    const record = turnStore.attach({ conversationKey: key, turnId: `t-${key}`, afterSeq: -1 });
    await finished;
    return { attempts, record };
  } finally {
    api.attachTurn = previous;
    turnStore._resetForTest();
  }
}

test("turnStore: many drops each followed by progress keep the turn going", async () => {
  const { record } = await runReconnectScenario("chat:budget-progress", 12, 12);
  assert.ok(!isLiveTurnStatus(record.status) && record.status !== TURN_STATUS.FAILED);
  assert.equal(record.text, "01234567891011");
});

test("turnStore: consecutive drops without progress fail as Connection lost", async () => {
  const { attempts, record } = await runReconnectScenario("chat:budget-stall", 2, 1000);
  assert.equal(record.status, TURN_STATUS.FAILED);
  assert.equal(record.error, "Connection lost");
  assert.equal(attempts, 2 + 5);
});

test("turnStore: stop ignores repeat clicks, handles rejection, and marks cancelled turn as STOPPED", async () => {
  turnStore._resetForTest();
  const prevStream = api.chatStream;
  const prevCancel = api.cancelTurn;
  const prevNotification = globalThis.Notification;
  const prevDoc = globalThis.document;

  const shown = [];
  class FakeNotification {
    constructor(title, opts) { shown.push({ title, opts }); }
    static permission = "granted";
  }
  globalThis.Notification = FakeNotification;
  globalThis.document = { hidden: true };

  let cancelCount = 0;
  let rejectFirst = true;
  api.cancelTurn = async () => {
    cancelCount++;
    if (rejectFirst) {
      rejectFirst = false;
      throw new Error("Cancel failed");
    }
    return { cancelled: true };
  };

  const encoder = new TextEncoder();
  let pushCancelled;
  const cancelledPromise = new Promise((r) => { pushCancelled = r; });
  api.chatStream = async () => ({
    headers: new Map([["x-kotoyose-turn-id", "t-cancel-1"]]),
    body: {
      getReader() {
        let step = 0;
        return {
          async read() {
            if (step === 0) {
              step++;
              return { done: false, value: encoder.encode(`id: 0\ndata: ${JSON.stringify({ choices: [{ delta: { content: "Partial" } }] })}\n\n`) };
            }
            if (step === 1) {
              step++;
              await cancelledPromise;
              return { done: false, value: encoder.encode(`id: 1\ndata: ${JSON.stringify({ error: { code: "cancelled", message: "Cancelled" } })}\n\nid: 2\ndata: [DONE]\n\n`) };
            }
            return { done: true, value: undefined };
          },
        };
      },
    },
  });

  try {
    const rec = turnStore.start({ conversationKey: "chat:stop-test", body: { model: "m", stream: true, messages: [] } });
    await flush();

    // First stop rejects -> cancelling resets to false
    await assert.rejects(() => turnStore.stop("chat:stop-test"), /Cancel failed/);
    assert.equal(rec.cancelling, false);

    // Second stop succeeds; immediate repeat stop is ignored
    const p1 = turnStore.stop("chat:stop-test");
    assert.equal(rec.cancelling, true);
    const p2 = await turnStore.stop("chat:stop-test");
    assert.equal(p2.cancelled, false);
    assert.equal(p2.alreadyStopping, true);
    await p1;
    assert.equal(cancelCount, 2);

    // Server emits cancelled frame followed by [DONE] -> status must be STOPPED (not FAILED or COMPLETED), no notification
    pushCancelled();
    await flush();
    assert.equal(rec.status, "stopped");
    assert.equal(rec.error, null);
    assert.equal(rec.cancelling, false);
    assert.equal(rec.cancelError, null);
    assert.equal(shown.length, 0, "Cancelled turn must not fire Turn failed notification");
    assert.equal(turnStore.statuses().has("chat:stop-test"), false);
  } finally {
    api.chatStream = prevStream;
    api.cancelTurn = prevCancel;
    globalThis.Notification = prevNotification;
    globalThis.document = prevDoc;
    turnStore._resetForTest();
  }
});

test("turnStore: visibilitychange marks open conversation read and notification click navigates", async () => {
  turnStore._resetForTest();
  const prevStream = api.chatStream;
  const prevNotification = globalThis.Notification;
  const prevDoc = globalThis.document;
  const prevWin = globalThis.window;
  const prevLoc = globalThis.location;

  const docListeners = {};
  let focused = false;
  const createdNotifications = [];
  class FakeNotification {
    constructor(title, opts) {
      this.title = title;
      this.opts = opts;
      this.closed = false;
      createdNotifications.push(this);
    }
    close() { this.closed = true; }
    static permission = "granted";
  }
  globalThis.Notification = FakeNotification;
  globalThis.window = { focus() { focused = true; } };
  globalThis.location = { hash: "#/chat" };
  globalThis.document = {
    hidden: true,
    addEventListener(type, fn) { (docListeners[type] ??= []).push(fn); },
    removeEventListener(type, fn) {
      if (docListeners[type]) docListeners[type] = docListeners[type].filter((f) => f !== fn);
    },
  };

  api.chatStream = async () => makeSseResponse([
    `id: 0\ndata: ${JSON.stringify({ choices: [{ delta: { content: "Hi" } }] })}\n\n`,
    "id: 1\ndata: [DONE]\n\n",
  ]);

  try {
    turnStore.setOpenConversation("chat:vis-change");
    turnStore.start({ conversationKey: "chat:vis-change", body: { model: "m", stream: true, messages: [] }, prompt: "Hello there" });
    await flush();

    assert.equal(turnStore.statuses().get("chat:vis-change"), TURN_STATUS.DONE_UNREAD);
    assert.equal(createdNotifications.length, 1);
    assert.ok(!createdNotifications[0].opts.body.includes("chat:vis-change"));
    createdNotifications[0].onclick?.();
    assert.equal(focused, true);
    assert.equal(globalThis.location.hash, "#/chat/chat%3Avis-change");

    // Becoming visible marks the open conversation read
    globalThis.document.hidden = false;
    for (const fn of docListeners.visibilitychange || []) fn();
    assert.equal(turnStore.statuses().has("chat:vis-change"), false);

    // Open and visible failed turn must NOT stick as unread in statuses()
    api.chatStream = async () => makeSseResponse([
      `id: 0\ndata: ${JSON.stringify({ error: { code: "boom", message: "Server error" } })}\n\n`,
    ]);
    turnStore.setOpenConversation("chat:vis-fail");
    turnStore.start({ conversationKey: "chat:vis-fail", body: { model: "m", stream: true, messages: [] } });
    await flush();
    assert.equal(turnStore.get("chat:vis-fail").status, TURN_STATUS.FAILED);
    assert.equal(turnStore.statuses().has("chat:vis-fail"), false, "Open visible failed turn must not leave badge");
  } finally {
    api.chatStream = prevStream;
    globalThis.Notification = prevNotification;
    globalThis.document = prevDoc;
    globalThis.window = prevWin;
    globalThis.location = prevLoc;
    turnStore._resetForTest();
  }
});

test("turnReducer: applyTurnFrame is pure and returns expected effects", () => {
  const entry = {
    record: createTurnRecord({ conversationKey: "chat:pure", model: "m" }),
    unread: false,
    cancelRequested: true,
    authoritativePendingIds: null,
    unseenPendingIds: null,
    snapshotSeq: null,
  };
  const started = applyTurnFrame(entry, {
    id: 0,
    event: "kotoyose",
    data: JSON.stringify({ kind: "turn_started", turn_id: "t-p1", interaction_id: 9 }),
  });
  assert.equal(started.control, "ok");
  assert.deepEqual(started.effects, [{ type: "trigger_cancel" }]);

  const approval = applyTurnFrame(entry, {
    id: 1,
    event: "kotoyose",
    data: JSON.stringify({ kind: "permission_request", request_id: "r-p1", title: "Write file" }),
  });
  assert.equal(approval.control, "ok");
  assert.deepEqual(approval.effects, [{ type: "notify_approval", requestId: "r-p1", title: "Write file" }]);
});

test("turnStore: live req-2 stays pending after syncActiveTurns and decideApproval on streaming turn", async () => {
  turnStore._resetForTest();
  const prevStream = api.chatStream;
  const prevTurns = api.chatTurns;
  const prevApprove = api.decideChatApproval;
  const encoder = new TextEncoder();
  let pushLive;
  const waitSecond = new Promise((r) => { pushLive = r; });

  api.chatStream = async () => ({
    headers: new Map([["x-kotoyose-turn-id", "t-switch"]]),
    body: {
      getReader() {
        let step = 0;
        return {
          async read() {
            if (step === 0) {
              step++;
              return {
                done: false,
                value: encoder.encode(
                  `id: 0\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "permission_request", request_id: "req-1", tool_call_id: "tc-1", title: "First tool", tool_kind: "execute" })}\n\n`,
                ),
              };
            }
            if (step === 1) {
              step++;
              await waitSecond;
              return {
                done: false,
                value: encoder.encode(
                  `id: 1\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "permission_request", request_id: "req-2", tool_call_id: "tc-2", title: "Second tool", tool_kind: "execute" })}\n\n`,
                ),
              };
            }
            return { done: true, value: undefined };
          },
        };
      },
    },
  });
  api.chatTurns = async () => ({
    turns: [{
      turn_id: "t-switch",
      conversation_key: "chat:switch-app",
      status: "awaiting_approval",
      last_seq: 0,
      pending_approvals: [{ request_id: "req-1", tool_call_id: "tc-1", title: "First tool", tool_kind: "execute" }],
    }],
  });
  api.decideChatApproval = async () => {};

  try {
    const rec = turnStore.start({ conversationKey: "chat:switch-app", body: { model: "m", stream: true, messages: [] } });
    await flush();
    assert.equal(rec.status, TURN_STATUS.AWAITING_APPROVAL);

    // Navigate away and back -> syncActiveTurns runs while stream is still active
    await turnStore.syncActiveTurns();
    await flush();

    await turnStore.decideApproval("chat:switch-app", "req-1", "allow_once");
    assert.equal(rec.status, TURN_STATUS.RUNNING);

    // New permission_request req-2 arrives at higher seq -> must remain pending (not "decided")
    pushLive();
    await flush();

    const req2 = rec.approvals.find((a) => a.request_id === "req-2");
    assert.ok(req2, "Expected req-2 in approvals");
    assert.equal(req2.decision, null, "Subsequent live req-2 must stay pending with decision === null");
    assert.equal(rec.status, TURN_STATUS.AWAITING_APPROVAL);
  } finally {
    api.chatStream = prevStream;
    api.chatTurns = prevTurns;
    api.decideChatApproval = prevApprove;
    turnStore._resetForTest();
  }
});

test("turnStore: reopen awaiting_approval replay [delta, decided req-old, delta, req-live] emits zero notifications and keeps status", async () => {
  turnStore._resetForTest();
  const prevTurns = api.chatTurns;
  const prevAttach = api.attachTurn;
  const prevNotification = globalThis.Notification;
  const prevDoc = globalThis.document;

  const shown = [];
  class FakeNotification {
    constructor(title, opts) { shown.push({ title, opts }); }
    static permission = "granted";
  }
  globalThis.Notification = FakeNotification;
  globalThis.document = { hidden: true };

  api.chatTurns = async () => ({
    turns: [{
      turn_id: "t-reopen-mix",
      conversation_key: "chat:reopen-mix",
      status: "awaiting_approval",
      last_seq: 4,
      pending_approvals: [{ request_id: "req-live", tool_call_id: "tc-2", title: "Live tool", tool_kind: "execute" }],
    }],
  });
  api.attachTurn = async () => makeSseResponse([
    `id: 0\ndata: ${JSON.stringify({ choices: [{ delta: { content: "Before " } }] })}\n\n`,
    `id: 1\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "permission_request", request_id: "req-old", tool_call_id: "tc-1", title: "Old tool", tool_kind: "read" })}\n\n`,
    `id: 2\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "thinking_delta", text: "Thinking..." })}\n\n`,
    `id: 3\ndata: ${JSON.stringify({ choices: [{ delta: { content: "Middle" } }] })}\n\n`,
    `id: 4\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "permission_request", request_id: "req-live", tool_call_id: "tc-2", title: "Live tool", tool_kind: "execute" })}\n\n`,
  ]);

  try {
    await turnStore.syncActiveTurns();
    await flush();

    const rec = turnStore.get("chat:reopen-mix");
    assert.equal(rec.text, "Before Middle");
    assert.equal(rec.thinking, "Thinking...");
    assert.equal(rec.status, TURN_STATUS.AWAITING_APPROVAL);
    assert.equal(shown.length, 0, "Replay must emit zero Approval required notifications");
    assert.equal(rec.approvals.length, 2);
    assert.ok(rec.approvals.find((a) => a.request_id === "req-old")?.decision);
    assert.equal(rec.approvals.find((a) => a.request_id === "req-live")?.decision, null);
  } finally {
    api.chatTurns = prevTurns;
    api.attachTurn = prevAttach;
    globalThis.Notification = prevNotification;
    globalThis.document = prevDoc;
    turnStore._resetForTest();
  }
});

test("turnReducer: replay seq <= snapshotSeq does not downgrade AWAITING_APPROVAL or emit notify_approval", () => {
  const entry = {
    record: createTurnRecord({ conversationKey: "chat:rep", status: TURN_STATUS.AWAITING_APPROVAL }),
    unread: false,
    cancelRequested: false,
    authoritativePendingIds: null,
    unseenPendingIds: null,
    snapshotSeq: null,
  };
  mergeApprovals(entry, [{ request_id: "req-live", title: "Live" }], 2);

  const deltaReplay = applyTurnFrame(entry, {
    id: 0,
    event: "",
    data: JSON.stringify({ choices: [{ delta: { content: "Replayed" } }] }),
  });
  assert.equal(deltaReplay.control, "ok");
  assert.equal(entry.record.status, TURN_STATUS.AWAITING_APPROVAL);

  const oldApproval = applyTurnFrame(entry, {
    id: 1,
    event: "kotoyose",
    data: JSON.stringify({ kind: "permission_request", request_id: "req-old", title: "Old" }),
  });
  assert.deepEqual(oldApproval.effects, []);

  const liveDelta = applyTurnFrame(entry, {
    id: 3,
    event: "",
    data: JSON.stringify({ choices: [{ delta: { content: " Live" } }] }),
  });
  assert.equal(liveDelta.control, "ok");
  assert.equal(entry.record.status, TURN_STATUS.RUNNING);
});

test("turnStore: syncActiveTurns populates resolvedModel from list and preserves pool -> alias on replay", async () => {
  turnStore._resetForTest();
  const prevTurns = api.chatTurns;
  const prevAttach = api.attachTurn;

  api.chatTurns = async () => ({
    turns: [{
      turn_id: "t-pool-sync",
      conversation_key: "chat:pool-sync",
      status: "running",
      model: "alias-member",
      resolved_model: "alias-member",
      last_seq: 2,
      pending_approvals: [],
    }],
  });
  api.attachTurn = async () => makeSseResponse([
    `id: 0\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "turn_started", turn_id: "t-pool-sync", requested: "my-pool" })}\n\n`,
    `id: 1\ndata: ${JSON.stringify({ model: "my-pool", choices: [{ delta: { role: "assistant" } }] })}\n\n`,
    `id: 2\ndata: ${JSON.stringify({ model: "alias-member", choices: [{ delta: { content: "Hi" } }] })}\n\n`,
  ]);

  try {
    await turnStore.syncActiveTurns();
    await flush();

    const rec = turnStore.get("chat:pool-sync");
    assert.ok(rec);
    assert.equal(rec.isPool, true);
    assert.equal(rec.model, "my-pool");
    assert.equal(rec.resolvedModel, "alias-member");
  } finally {
    api.chatTurns = prevTurns;
    api.attachTurn = prevAttach;
    turnStore._resetForTest();
  }
});

test("turnStore: clearCompletedProvisionals only clears entries in reloaded list or ended before reload snapshot", async () => {
  turnStore._resetForTest();
  const prevStream = api.chatStream;
  api.chatStream = async () => makeSseResponse([
    `id: 0\ndata: ${JSON.stringify({ choices: [{ delta: { content: "ok" } }] })}\n\n`,
    "id: 1\ndata: [DONE]\n\n",
  ]);

  try {
    // 1. Entry A completes BEFORE reload snapshot is captured
    turnStore.start({ conversationKey: "chat:before", body: { model: "m", stream: true, messages: [] }, title: "Before" });
    await flush();

    const snapshot = turnStore.captureReloadSnapshot();

    // 2. Entry B and Entry C complete AFTER reload snapshot is captured
    turnStore.start({ conversationKey: "chat:after-missing", body: { model: "m", stream: true, messages: [] }, title: "AfterMissing" });
    turnStore.start({ conversationKey: "chat:after-present", body: { model: "m", stream: true, messages: [] }, title: "AfterPresent" });
    await flush();

    // Reload returns only chat:after-present
    turnStore.clearCompletedProvisionals([{ conversation_key: "chat:after-present" }], snapshot);

    const remainingKeys = turnStore.provisionalSessions().map((s) => s.conversation_key);
    assert.deepEqual(remainingKeys, ["chat:after-missing"]);
  } finally {
    api.chatStream = prevStream;
    turnStore._resetForTest();
  }
});

test("turnStore: a rejected Stop can be retried", async () => {
  turnStore._resetForTest();
  const previous = api.cancelTurn;
  let attempts = 0;
  api.cancelTurn = async () => ({ cancelled: ++attempts === 2 });
  api.chatTurns = async () => ({
    turns: [{ turn_id: "stop", conversation_key: "chat:stop-retry", status: "running" }],
  });
  try {
    await turnStore.syncActiveTurns();
    await assert.rejects(turnStore.stop("chat:stop-retry"), /Could not stop/);
    assert.equal(turnStore.get("chat:stop-retry").cancelling, false);
    assert.match(turnStore.get("chat:stop-retry").cancelError, /Could not stop/);
    assert.deepEqual(await turnStore.stop("chat:stop-retry"), { cancelled: true });
    assert.equal(turnStore.get("chat:stop-retry").cancelError, null);
  } finally {
    api.cancelTurn = previous;
    turnStore._resetForTest();
  }
});
