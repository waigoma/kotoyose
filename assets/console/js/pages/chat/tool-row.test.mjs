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

test("buildToolRow renders only present fields, uses div for empty rows, and keeps untrusted text safe", () => {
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
  assert.equal(minimalRow.querySelectorAll("details").length, 0, "Empty row must not render interactive <details>");
  assert.equal(minimalRow.querySelectorAll("summary").length, 0, "Empty row must not render <summary>");
  assert.ok(minimalRow.querySelectorAll("div").some((d) => d.className.includes("chat-tool-row") && d.className.includes("is-empty")));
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
  assert.equal(execRow.querySelectorAll("details").length, 1);
  assert.ok(execRow.textContent.includes("$ echo '<script>'"));
  assert.ok(execRow.textContent.includes("<img onerror=alert(1)>"));
  assert.equal(execRow.querySelectorAll("img").length, 0);
  assert.equal(execRow.querySelectorAll("script").length, 0);
});

test("buildToolRow avoids duplicate diff on edit/write when output.diffs is present and labels Changes", () => {
  installFakeDom();
  const previewRow = buildToolRow({
    id: "ed-1",
    kind: "tool_call",
    toolKind: "edit",
    toolName: "Edit",
    title: "Edit file",
    status: "in_progress",
    input: { file_path: "src/app.js", old_string: "a = 1", new_string: "a = 2" },
    output: undefined,
  });
  assert.equal(
    previewRow.querySelectorAll("div").filter((d) => d.className.split(/\s+/).includes("diff-view")).length,
    1,
    "Preview before output.diffs must render input diff",
  );
  assert.ok(previewRow.textContent.includes("running"), "in_progress must display as running");

  const completedRow = buildToolRow({
    id: "ed-1",
    kind: "tool_call",
    toolKind: "edit",
    toolName: "Edit",
    title: "Edit file",
    status: "completed",
    input: { file_path: "src/app.js", old_string: "a = 1", new_string: "a = 2" },
    output: { diffs: [{ path: "src/app.js", old_text: "a = 1", new_text: "a = 2" }] },
  });
  assert.equal(
    completedRow.querySelectorAll("div").filter((d) => d.className.split(/\s+/).includes("diff-view")).length,
    1,
    "Completed edit row with output.diffs must render diff once, not twice",
  );
  assert.ok(completedRow.textContent.includes("Changes"), "Diffs section must be labelled Changes");
  assert.ok(completedRow.textContent.includes("src/app.js"), "Input metadata path must still render");
});

test("buildToolRow clamps summary, drops summary matching output.text, and styles status/error/badge", () => {
  installFakeDom();
  const matchingSummaryRow = buildToolRow({
    id: "sum-1",
    kind: "tool_call",
    toolKind: null,
    toolName: "Bash",
    title: "Bash",
    status: "in_progress",
    summary: "full tool output",
    input: { command: "echo hi" },
    output: { text: "full tool output" },
  });
  assert.equal(
    matchingSummaryRow.querySelectorAll("span").filter((s) => s.className.includes("chat-tool-summary-text")).length,
    0,
    "Summary matching output.text must be dropped from header",
  );
  assert.equal(
    matchingSummaryRow.querySelectorAll("span").filter((s) => s.className.includes("place-tag")).length,
    0,
    "kindBadge must not duplicate title when toolKind and title are absent",
  );
  const runningDot = matchingSummaryRow.querySelectorAll("span").find((s) => s.className.split(/\s+/).includes("dot"));
  assert.ok(runningDot.className.includes("ring-positive"), "in_progress must use ring-positive dot");

  const longSummary = "word ".repeat(60);
  const longRow = buildToolRow({
    id: "sum-2",
    kind: "tool_call",
    toolKind: null,
    toolName: "Read",
    title: "Read file",
    status: null,
    summary: longSummary,
    input: { path: "a.txt" },
    output: { text: "ok", exit_code: 2 },
  });
  const summarySpan = longRow.querySelectorAll("span").find((s) => s.className.includes("chat-tool-summary-text"));
  assert.ok(summarySpan && summarySpan.textContent.length < longSummary.length, "Long header summary must be clamped");
  const unknownDot = longRow.querySelectorAll("span").find((s) => s.className.split(/\s+/).includes("dot"));
  assert.equal(unknownDot.className.trim(), "dot", "Unknown status must use neutral dot, not warning");
  assert.ok(
    longRow.querySelectorAll("details").some((d) => d.className.includes("is-error")),
    "Non-zero exit_code must mark row with is-error",
  );
});
