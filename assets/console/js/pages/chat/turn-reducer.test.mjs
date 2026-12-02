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
