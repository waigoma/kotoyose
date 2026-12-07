import assert from "node:assert/strict";
import { test } from "node:test";
import {
  applyResponseHeaders,
  applyTurnFrame,
  applyTurnListItem,
  createTurnRecord,
} from "./turn-reducer.js";
import { TURN_STATUS } from "./turn-status.js";

function makeEntry(overrides = {}) {
  return {
    record: createTurnRecord({ conversationKey: "chat:pool-test", ...overrides }),
    unread: false,
    cancelRequested: false,
    authoritativePendingIds: null,
    unseenPendingIds: null,
    snapshotSeq: null,
  };
}

test("E1 header path: x-resolved-model sets resolvedModel and takes precedence over chunks and list", () => {
  const entry = makeEntry({ model: "my-pool" });
  applyResponseHeaders(entry, {
    headers: new Map([
      ["x-kotoyose-turn-id", "t-hdr"],
      ["x-resolved-model", "alias-header"],
    ]),
  });
  assert.equal(entry.record.resolvedModel, "alias-header");

  // Later chunk with a different model or list sync must not overwrite the header value.
  applyTurnFrame(entry, {
    id: 0,
    event: "kotoyose",
    data: JSON.stringify({ object: "kotoyose.event", kind: "turn_started", requested: "my-pool" }),
  });
  applyTurnFrame(entry, {
    id: 1,
    event: "",
    data: JSON.stringify({ model: "alias-chunk", choices: [{ delta: { content: "Hi" } }] }),
  });
  applyTurnListItem(entry.record, { model: "alias-list", resolved_model: "alias-list" });
  assert.equal(entry.record.resolvedModel, "alias-header");
  assert.equal(entry.record.isPool, true);
});

test("E1 chunk path: pool turn resolves from first chunk whose model differs from requested", () => {
  const entry = makeEntry({ model: "my-pool" });
  applyTurnFrame(entry, {
    id: 0,
    event: "kotoyose",
    data: JSON.stringify({ object: "kotoyose.event", kind: "turn_started", turn_id: "t-pool", requested: "my-pool" }),
  });
  assert.equal(entry.record.isPool, true);
  assert.equal(entry.record.requestedModel, "my-pool");
  assert.equal(entry.record.resolvedModel, null);

  // Frame id 1: assistant role chunk carries requested name -> still unresolved
  applyTurnFrame(entry, {
    id: 1,
    event: "",
    data: JSON.stringify({ model: "my-pool", choices: [{ delta: { role: "assistant" } }] }),
  });
  assert.equal(entry.record.resolvedModel, null);

  // First chunk after member selection carries resolved alias
  applyTurnFrame(entry, {
    id: 2,
    event: "",
    data: JSON.stringify({ model: "alias-a", choices: [{ delta: { content: "Hello" } }] }),
  });
  assert.equal(entry.record.resolvedModel, "alias-a");
  assert.equal(entry.record.model, "my-pool");

  // Later chunk with another model keeps the first resolved model
  applyTurnFrame(entry, {
    id: 3,
    event: "",
    data: JSON.stringify({ model: "alias-b", choices: [{ delta: {}, finish_reason: "stop" }] }),
  });
  assert.equal(entry.record.resolvedModel, "alias-a");
});

test("E1 list path: applyTurnListItem sets resolvedModel and preserves pool -> alias on replay", () => {
  const entry = makeEntry({ model: "alias-a" });
  applyTurnListItem(entry.record, {
    turn_id: "t-list",
    model: "alias-a",
    resolved_model: "alias-a",
  });
  assert.equal(entry.record.resolvedModel, "alias-a");

  // Re-attach replays frame 0 turn_started with requested pool name -> restores pool -> alias pair
  applyTurnFrame(entry, {
    id: 0,
    event: "kotoyose",
    data: JSON.stringify({ object: "kotoyose.event", kind: "turn_started", turn_id: "t-list", requested: "my-pool" }),
  });
  assert.equal(entry.record.isPool, true);
  assert.equal(entry.record.model, "my-pool");
  assert.equal(entry.record.resolvedModel, "alias-a");

  // If chunk later arrives with a different alias, chunk beats list priority
  const entry2 = makeEntry({ model: "my-pool" });
  applyTurnListItem(entry2.record, { model: "alias-list", resolved_model: "alias-list" });
  assert.equal(entry2.record.resolvedModel, "alias-list");
  applyTurnFrame(entry2, {
    id: 0,
    event: "kotoyose",
    data: JSON.stringify({ object: "kotoyose.event", kind: "turn_started", requested: "my-pool" }),
  });
  applyTurnFrame(entry2, {
    id: 1,
    event: "",
    data: JSON.stringify({ model: "alias-chunk", choices: [{ delta: { content: "ok" } }] }),
  });
  assert.equal(entry2.record.resolvedModel, "alias-chunk");
});

test("E1 unresolved pool turn: never guesses resolvedModel and keeps only the pool name", () => {
  const entry = makeEntry({ model: "my-pool" });
  applyTurnFrame(entry, {
    id: 0,
    event: "kotoyose",
    data: JSON.stringify({ object: "kotoyose.event", kind: "turn_started", turn_id: "t-unres", requested: "my-pool" }),
  });
  applyTurnFrame(entry, {
    id: 1,
    event: "",
    data: JSON.stringify({ model: "my-pool", choices: [{ delta: { role: "assistant" } }] }),
  });
  const errRes = applyTurnFrame(entry, {
    id: 2,
    event: "",
    data: JSON.stringify({ error: { code: "pool_exhausted", message: "No healthy member" } }),
  });
  assert.equal(errRes.control, "error");
  assert.equal(entry.record.status, TURN_STATUS.FAILED);
  assert.equal(entry.record.isPool, true);
  assert.equal(entry.record.model, "my-pool");
  assert.equal(entry.record.resolvedModel, null);
});

test("F1 live text_block_start: breaks only on text_block_start, never on tool events", () => {
  const entry = makeEntry({ model: "codex-auth-test" });

  // text_block_start before any text must not prepend a blank line
  applyTurnFrame(entry, {
    id: 0,
    event: "kotoyose",
    data: JSON.stringify({ object: "kotoyose.event", kind: "text_block_start" }),
  });
  applyTurnFrame(entry, {
    id: 1,
    event: "",
    data: JSON.stringify({ choices: [{ delta: { content: "No such file " } }] }),
  });
  // Tool and usage events between chunks without text_block_start must NOT split mid-sentence
  applyTurnFrame(entry, {
    id: 2,
    event: "kotoyose",
    data: JSON.stringify({ object: "kotoyose.event", kind: "tool_call", id: "c1", name: "commandExecution" }),
  });
  applyTurnFrame(entry, {
    id: 3,
    event: "kotoyose",
    data: JSON.stringify({ object: "kotoyose.event", kind: "tool_result", id: "c1", ok: false }),
  });
  applyTurnFrame(entry, {
    id: 4,
    event: "",
    data: JSON.stringify({ choices: [{ delta: { content: "or directory." } }] }),
  });
  assert.equal(entry.record.text, "No such file or directory.");

  // Explicit text_block_start starts a new paragraph
  applyTurnFrame(entry, {
    id: 5,
    event: "kotoyose",
    data: JSON.stringify({ object: "kotoyose.event", kind: "text_block_start" }),
  });
  applyTurnFrame(entry, {
    id: 6,
    event: "",
    data: JSON.stringify({ choices: [{ delta: { content: "Done." } }] }),
  });
  assert.equal(entry.record.text, "No such file or directory.\n\nDone.");
  // text_block_start must not pollute tool events or eventLog
  assert.equal(entry.record.events.some((e) => e.kind === "text_block_start"), false);
  assert.equal(entry.record.eventLog.some((e) => e.kind === "text_block_start"), false);

  // If text already ends with newline, text_block_start does not add an extra blank line
  applyTurnFrame(entry, {
    id: 7,
    event: "",
    data: JSON.stringify({ choices: [{ delta: { content: "\n" } }] }),
  });
  applyTurnFrame(entry, {
    id: 8,
    event: "kotoyose",
    data: JSON.stringify({ object: "kotoyose.event", kind: "text_block_start" }),
  });
  applyTurnFrame(entry, {
    id: 9,
    event: "",
    data: JSON.stringify({ choices: [{ delta: { content: "Next." } }] }),
  });
  assert.equal(entry.record.text, "No such file or directory.\n\nDone.\nNext.");
});

test("G1 & G2: live eventLog and historical interaction_events share row-kind policy and produce identical trajectory rows", async () => {
  const { buildTurnTrajectoryRows } = await import("./trajectory.js");
  const { extractTurnSummary } = await import("./chat-metrics.js");

  // 同一のイベント列をライブ (SSE フレーム) と履歴 (interaction_events) の両経路に通す。
  const liveEntry = makeEntry({ model: "harness-oneshot" });
  const liveFrames = [
    { id: 0, event: "kotoyose", data: JSON.stringify({ object: "kotoyose.event", kind: "turn_started", turn_id: "t-eq", context_breakdown: { system_prompt_tokens: 100 } }) },
    { id: 1, event: "kotoyose", data: JSON.stringify({ object: "kotoyose.event", kind: "thinking_delta", text: "Plan " }) },
    { id: 2, event: "kotoyose", data: JSON.stringify({ object: "kotoyose.event", kind: "thinking_delta", text: "step." }) },
    { id: 3, event: "kotoyose", data: JSON.stringify({ object: "kotoyose.event", kind: "tool_call", id: "tc-1", name: "Read", tool_kind: "read", title: "Read", input: { file_path: "/tmp/notes.txt" }, status: "in_progress" }) },
    { id: 4, event: "kotoyose", data: JSON.stringify({ object: "kotoyose.event", kind: "tool_result", id: "tc-1", ok: true, summary: "ok" }) },
    { id: 5, event: "kotoyose", data: JSON.stringify({ object: "kotoyose.event", kind: "text_block_start" }) },
    { id: 6, event: "", data: JSON.stringify({ choices: [{ delta: { content: "Answer." } }] }) },
    { id: 7, event: "kotoyose", data: JSON.stringify({ object: "kotoyose.event", kind: "usage", prompt_tokens: 6, completion_tokens: 767, context_tokens: 102689 }) },
    { id: 8, event: "", data: "[DONE]" },
  ];
  for (const frame of liveFrames) applyTurnFrame(liveEntry, frame);

  const histEvents = [
    { seq: 0, kind: "thinking_delta", payload: { type: "thinking_delta", text: "Plan " } },
    { seq: 1, kind: "thinking_delta", payload: { type: "thinking_delta", text: "step." } },
    { seq: 2, kind: "tool_call", payload: { type: "tool_call", id: "tc-1", name: "Read", kind: "read", title: "Read", input: { file_path: "/tmp/notes.txt" }, status: "in_progress" } },
    { seq: 3, kind: "tool_result", payload: { type: "tool_result", id: "tc-1", is_error: false, summary: "ok" } },
    { seq: 4, kind: "text_delta", payload: { type: "text_delta", text: "Answer." } },
    { seq: 5, kind: "usage", payload: { type: "usage", prompt_tokens: 6, completion_tokens: 767, context_tokens: 102689 } },
    { seq: 6, kind: "done", payload: { type: "done", finish_reason: "stop" } },
  ];

  const liveSummary = extractTurnSummary({ _turnRecord: liveEntry.record, model: "harness-oneshot" });
  const histSummary = extractTurnSummary({ id: 1, model: "harness-oneshot", status: "completed" }, histEvents);

  const project = (rows) => rows.map((r) => ({
    kind: r.kind,
    displayKind: r.displayKind,
    title: r.title,
    status: r.status,
    isError: r.isError,
  }));

  const liveRows = project(buildTurnTrajectoryRows(liveSummary, 0));
  const histRows = project(buildTurnTrajectoryRows(histSummary, 0));

  assert.deepEqual(liveRows, histRows, "Live and history trajectory rows must match for the same event sequence");
  assert.deepEqual(liveRows.map((r) => r.displayKind), ["thinking", "read", "usage"]);
  assert.equal(liveEntry.record.eventLog.some((e) => e.kind === "turn_started"), false, "turn_started must not become a trajectory row");
  assert.deepEqual(liveEntry.record.contextBreakdown, { system_prompt_tokens: 100 }, "contextBreakdown must still be preserved");

  // G1: cancelled error maps through shared stopped status in both live and history
  const cancelledLive = makeEntry({ model: "harness-oneshot" });
  applyTurnFrame(cancelledLive, {
    id: 0,
    event: "",
    data: JSON.stringify({ error: { code: "cancelled", message: "turn cancelled" } }),
  });
  const cancelledHistEvents = [
    { seq: 0, kind: "error", payload: { type: "error", code: "cancelled", message: "turn cancelled", retryable: false } },
  ];
  const cancelledLiveRows = project(buildTurnTrajectoryRows(
    extractTurnSummary({ _turnRecord: cancelledLive.record, model: "harness-oneshot" }),
    0,
  ));
  const cancelledHistRows = project(buildTurnTrajectoryRows(
    extractTurnSummary({ id: 2, model: "harness-oneshot", status: "failed", error_message: "turn cancelled" }, cancelledHistEvents),
    0,
  ));
  assert.deepEqual(cancelledLiveRows, cancelledHistRows);
  assert.deepEqual(cancelledHistRows, [{
    kind: TURN_STATUS.STOPPED,
    displayKind: TURN_STATUS.STOPPED,
    title: "Stopped",
    status: null,
    isError: false,
  }]);
});

test("acp_text_after_tool_starts_new_block", () => {
  for (const kind of ["tool_call", "tool_call_update"]) {
    const entry = makeEntry();
    const frame = (payload) => applyTurnFrame(entry, { data: JSON.stringify(payload) });
    const text = (content) => frame({ choices: [{ delta: { content } }] });
    text("Before");
    frame({ object: "kotoyose.event", kind, id: "tool" });
    text("After");
    text(" continued");
    assert.equal(entry.record.text, "Before\n\nAfter continued");
  }
});

test("terminal frames retain server metrics on success and cancellation", () => {
  const metrics = { ttft_ms: 1200, gen_ms: 500, tokens: 21, estimated: true, tokens_per_second: 42 };
  const success = makeEntry();
  applyTurnFrame(success, {
    id: 1,
    data: JSON.stringify({ choices: [{ delta: {}, finish_reason: "stop" }], metrics }),
  });
  assert.deepEqual(success.record.metrics, metrics);

  const cancelled = makeEntry();
  const output = applyTurnFrame(cancelled, {
    id: 1,
    data: JSON.stringify({ error: { code: "cancelled", message: "Stopped" }, metrics }),
  });
  assert.equal(output.control, "cancelled");
  assert.deepEqual(cancelled.record.metrics, metrics);

  const restored = makeEntry();
  assert.equal(applyTurnListItem(restored.record, { metrics }), true);
  assert.deepEqual(restored.record.metrics, metrics);
});

test("turn list polling keeps the insights version stable for equal metrics", () => {
  const { record } = makeEntry();
  const metrics = { ttft_ms: 100, gen_ms: 500, tokens: 20, estimated: false, tokens_per_second: 40 };
  assert.equal(applyTurnListItem(record, { metrics }), true);
  const version = record.insightsVersion;
  assert.equal(applyTurnListItem(record, { metrics: { ...metrics } }), false);
  assert.equal(record.insightsVersion, version);
  assert.equal(applyTurnListItem(record, { metrics: { ...metrics, estimated: true } }), true);
  assert.equal(record.insightsVersion, version + 1);
});

test("turnOrigin and wakeNotices propagate from list items and turn_started frames", () => {
  const notices = [{ task_id: "t1", agent: "writer", status: "completed" }];
  const fromList = makeEntry();
  assert.equal(applyTurnListItem(fromList.record, { turn_origin: "wake", wake_notices: notices }), true);
  assert.equal(fromList.record.turnOrigin, "wake");
  assert.deepEqual(fromList.record.wakeNotices, notices);

  const fromFrame = makeEntry();
  applyTurnFrame(fromFrame, {
    id: 0,
    event: "kotoyose",
    data: JSON.stringify({
      object: "kotoyose.event",
      kind: "turn_started",
      turn_id: "t-wake-1",
      turn_origin: "wake",
      wake_notices: notices,
    }),
  });
  assert.equal(fromFrame.record.turnOrigin, "wake");
  assert.deepEqual(fromFrame.record.wakeNotices, notices);
});
