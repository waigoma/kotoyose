import assert from "node:assert/strict";
import { test } from "node:test";
import { installFakeDom } from "../../../../../tests/support/fake-dom.mjs";
import {
  buildToolRow,
  isIgnoredTimelineEvent,
  isThinkingEvent,
  mergeToolEntry,
  normalizeToolEvent,
  resolveToolKind,
} from "./tool-row.js";

test("normalizeToolEvent handles live SSE and historical InteractionEventRow shapes", () => {
  const live = normalizeToolEvent({
    object: "kotoyose.event",
    kind: "tool_call",
    id: "tc-1",
    name: "Bash",
    input: { command: "ls -la" },
  });
  assert.equal(live.eventKind, "tool_call");
  assert.equal(live.id, "tc-1");
  assert.equal(live.toolName, "Bash");
  assert.deepEqual(live.input, { command: "ls -la" });

  const histCall = normalizeToolEvent({
    id: 999,
    seq: 1,
    kind: "tool_call",
    tool_name: "Edit",
    payload: {
      type: "tool_call",
      id: "tc-edit",
      name: "Edit",
      kind: "edit",
      title: "Edit file",
      input: { path: "a.js", old_text: "x", new_text: "y" },
    },
  });
  assert.equal(histCall.id, "tc-edit", "Must key on payload.id, never DB row id");
  assert.equal(histCall.toolKind, "edit");
  assert.equal(histCall.title, "Edit file");

  const histRes = normalizeToolEvent({
    id: 1000,
    seq: 2,
    kind: "tool_result",
    tool_name: "Edit",
    summary: "Edited",
    payload: {
      type: "tool_result",
      id: "tc-edit",
      ok: true,
      summary: "Edited",
      output: { diffs: [{ path: "a.js", old_text: "x", new_text: "y" }] },
    },
  });
  assert.equal(histRes.id, "tc-edit");
  assert.equal(histRes.ok, true);
  assert.equal(histRes.output.diffs.length, 1);

  assert.equal(isThinkingEvent("thinking_delta"), true);
  assert.equal(isIgnoredTimelineEvent("text_delta"), true);
  assert.equal(isIgnoredTimelineEvent("usage"), true);
});

test("mergeToolEntry merges tool_call_update into tool_call without losing title or input", () => {
  const first = mergeToolEntry({}, normalizeToolEvent({
    kind: "tool_call",
    id: "t-1",
    name: "Bash",
    tool_kind: "execute",
    title: "Run tests",
    input: { command: "npm test" },
  }));
  const merged = mergeToolEntry(first, normalizeToolEvent({
    kind: "tool_call_update",
    id: "t-1",
    ok: false,
    summary: "Failed",
    output: { text: "err", exit_code: 1, truncated: true },
  }));

  assert.equal(merged.title, "Run tests");
  assert.equal(merged.status, "failed");
  assert.equal(merged.summary, "Failed");
  assert.deepEqual(merged.input, { command: "npm test" });
  assert.deepEqual(merged.output, { text: "err", exit_code: 1, truncated: true });
});

test("resolveToolKind maps explicit kind or known tool name", () => {
  assert.equal(resolveToolKind({ toolKind: "execute", toolName: "Custom" }), "execute");
  assert.equal(resolveToolKind({ toolKind: null, toolName: "Bash" }), "execute");
  assert.equal(resolveToolKind({ toolKind: null, toolName: "Write" }), "write");
  assert.equal(resolveToolKind({ toolKind: null, toolName: "Read" }), "");
});

test("buildToolRow renders only present fields and keeps untrusted text safe", () => {
  installFakeDom();
  const minimalRow = buildToolRow({
    id: "min-1",
    kind: "tool_call",
    toolKind: null,
    toolName: "Ping",
    title: "Ping <server>",
    status: null,
    summary: null,
    input: undefined,
    output: undefined,
  });
  assert.equal(minimalRow.querySelectorAll("details").length, 1);
  assert.ok(minimalRow.textContent.includes("Ping <server>"));
  assert.equal(minimalRow.querySelectorAll("pre").length, 0, "Absent input/output must not invent blocks");
  assert.ok(!minimalRow.textContent.includes("exit"), "Absent exit_code must not invent exit label");

  const execRow = buildToolRow({
    id: "ex-1",
    kind: "tool_call",
    toolKind: "execute",
    toolName: "Bash",
    title: "Echo",
    status: "completed",
    summary: null,
    input: { command: "echo '<script>'" },
    output: { text: "<img onerror=alert(1)>", exit_code: 0 },
  });
  assert.ok(execRow.textContent.includes("$ echo '<script>'"));
  assert.ok(execRow.textContent.includes("<img onerror=alert(1)>"));
  assert.equal(execRow.querySelectorAll("img").length, 0);
  assert.equal(execRow.querySelectorAll("script").length, 0);
});
