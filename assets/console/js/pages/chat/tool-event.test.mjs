import assert from "node:assert/strict";
import { test } from "node:test";
import {
  OUTPUT_PREVIEW_LINES,
  SUMMARY_MAX_CHARS,
  appendTextWithBreak,
  extractToolHeaderDetail,
  formatActivitySummary,
  formatHeaderSummary,
  formatToolStatus,
  isEntryActive,
  isEntryFailed,
  isIgnoredTimelineEvent,
  isThinkingEvent,
  mergeToolEntry,
  normalizeToolEvent,
  reconstructTextFromEvents,
  resolveToolKind,
  shouldShowKindBadge,
  splitPreviewLines,
  stripShellWrapper,
} from "./tool-event.js";

test("normalizeToolEvent handles live, historical, and subagent_progress alias shapes without DOM", () => {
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

  const subagent = normalizeToolEvent({
    object: "kotoyose.event",
    kind: "subagent_progress",
    id: "sub-1",
    alias: "researcher",
    status: "in_progress",
    summary: "Searching codebase",
  });
  assert.equal(subagent.title, "researcher");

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

  assert.equal(isThinkingEvent("thinking_delta"), true);
  assert.equal(isIgnoredTimelineEvent("text_delta"), true);
  assert.equal(isIgnoredTimelineEvent("usage"), true);
  assert.equal(isIgnoredTimelineEvent("error"), true);
  assert.equal(isIgnoredTimelineEvent("permission_request"), true);
});

test("mergeToolEntry, resolveToolKind, and status/activity helpers behave consistently", () => {
  const first = mergeToolEntry({}, normalizeToolEvent({
    kind: "tool_call",
    id: "t-1",
    name: "Bash",
    tool_kind: "execute",
    title: "Run tests",
    input: { command: "npm test" },
  }));
  assert.equal(isEntryActive(first), true);
  assert.equal(isEntryFailed(first), false);
  assert.equal(formatToolStatus(first.status), "running");

  const merged = mergeToolEntry(first, normalizeToolEvent({
    kind: "tool_call_update",
    id: "t-1",
    ok: false,
    summary: "Failed",
    output: { text: "err", exit_code: 1, truncated: true },
  }));
  assert.equal(merged.status, "failed");
  assert.equal(isEntryActive(merged), false);
  assert.equal(isEntryFailed(merged), true);
  assert.equal(isEntryActive({ status: "running" }), true);
  assert.equal(isEntryFailed({ status: "completed", output: { exit_code: 2 } }), true);
  assert.equal(isEntryFailed({ status: "error" }), true);
  assert.equal(resolveToolKind({ toolKind: null, toolName: "Write" }), "write");
});

test("formatHeaderSummary drops summary matching output.text and clamps to SUMMARY_MAX_CHARS", () => {
  assert.equal(
    formatHeaderSummary({ summary: "hello world\n", output: { text: "hello world" } }),
    null,
  );
  const longText = "x".repeat(SUMMARY_MAX_CHARS + 40);
  const clamped = formatHeaderSummary({ summary: longText, output: { text: "different" } });
  assert.ok(clamped);
  assert.equal(clamped.length, SUMMARY_MAX_CHARS);
  assert.ok(clamped.endsWith("…"));
});

test("mergeToolEntry handles tool_result arriving before tool_call without keeping 'tool_result' title or reverting status", () => {
  const resultFirst = mergeToolEntry({}, normalizeToolEvent({
    kind: "tool_result",
    id: "tc-order",
    ok: true,
    output: { text: "ok", exit_code: 0 },
  }));
  assert.equal(resultFirst.status, "completed");

  const afterCall = mergeToolEntry(resultFirst, normalizeToolEvent({
    kind: "tool_call",
    id: "tc-order",
    name: "Bash",
    tool_kind: "execute",
    status: "in_progress",
    input: { command: "ls" },
  }));
  assert.equal(afterCall.title, "Bash", "Late tool_call name must replace generic 'tool_result' title");
  assert.equal(afterCall.status, "completed", "Late tool_call must not overwrite completed status with in_progress");
  assert.equal(afterCall.kind, "tool_call");
  assert.deepEqual(afterCall.input, { command: "ls" });
  assert.deepEqual(afterCall.output, { text: "ok", exit_code: 0 });
});

test("stripShellWrapper unwraps zsh/bash/sh -lc/-c wrappers cleanly", () => {
  assert.equal(stripShellWrapper("/usr/bin/zsh -lc 'cat /tmp/work/missing.txt'"), "cat /tmp/work/missing.txt");
  assert.equal(stripShellWrapper('/bin/bash -c "ls -la /tmp/work"'), "ls -la /tmp/work");
  assert.equal(stripShellWrapper("bash -lc 'sleep 6; ls -la'"), "sleep 6; ls -la");
  assert.equal(stripShellWrapper("sh -c 'wc -l notes.txt'"), "wc -l notes.txt");
  assert.equal(stripShellWrapper("cargo test --workspace"), "cargo test --workspace");
});

test("extractToolHeaderDetail builds structured summaries from input and shouldShowKindBadge is case-insensitive", () => {
  const execDetail = extractToolHeaderDetail({
    toolKind: "execute",
    toolName: "Bash",
    title: "Bash",
    input: { command: "/usr/bin/zsh -lc 'cat /tmp/work/notes.txt'" },
  });
  assert.equal(execDetail.type, "command");
  assert.equal(execDetail.text, "cat /tmp/work/notes.txt");

  const readDetail = extractToolHeaderDetail({
    toolKind: "read",
    toolName: "Read",
    title: "Read",
    input: { file_path: "/tmp/t1-visual/work/notes.txt" },
  });
  assert.equal(readDetail.type, "path");
  assert.equal(readDetail.dir, "/tmp/t1-visual/work/");
  assert.equal(readDetail.name, "notes.txt");

  assert.equal(shouldShowKindBadge("read", "Read"), false);
  assert.equal(shouldShowKindBadge("edit", "Edit"), false);
  assert.equal(shouldShowKindBadge("execute", "Bash"), true);
});

test("splitPreviewLines caps output at OUTPUT_PREVIEW_LINES", () => {
  assert.equal(OUTPUT_PREVIEW_LINES, 20);
  const shortText = "a\nb\nc";
  assert.equal(splitPreviewLines(shortText).truncated, false);
  const longText = Array.from({ length: 25 }, (_, i) => `line ${i + 1}`).join("\n");
  const split = splitPreviewLines(longText);
  assert.equal(split.truncated, true);
  assert.equal(split.hiddenLines, 5);
  assert.equal(split.preview.split("\n").length, 20);
});

test("appendTextWithBreak and reconstructTextFromEvents insert blank line after tool events unless text ends with newline", () => {
  assert.equal(appendTextWithBreak("in order.", "Both failed.", true), "in order.\n\nBoth failed.");
  assert.equal(appendTextWithBreak("in order.\n", "Both failed.", true), "in order.\nBoth failed.");
  assert.equal(appendTextWithBreak("in order.", "Both failed.", false), "in order.Both failed.");

  const reconstructed = reconstructTextFromEvents([
    { kind: "text_delta", payload: { type: "text_delta", text: "I'll run both commands in order." } },
    { kind: "tool_call", payload: { type: "tool_call", id: "c1", name: "Bash" } },
    { kind: "tool_result", payload: { type: "tool_result", id: "c1", ok: false } },
    { kind: "text_delta", payload: { type: "text_delta", text: "Both commands failed." } },
  ]);
  assert.equal(reconstructed, "I'll run both commands in order.\n\nBoth commands failed.");
});

test("formatActivitySummary formats step counts, tool names, and failures", () => {
  assert.equal(
    formatActivitySummary([
      { toolName: "Read", title: "Read", status: "completed" },
      { toolName: "Bash", title: "Bash", status: "completed" },
      { toolName: "Edit", title: "Edit", status: "completed" },
      { toolName: "Bash", title: "Bash", status: "completed" },
    ]),
    "4 steps · Read, Bash, Edit, Bash",
  );
  assert.equal(
    formatActivitySummary([
      { toolName: "Bash", title: "Bash", status: "failed" },
      { toolName: "Bash", title: "Bash", status: "failed" },
    ]),
    "2 steps · Bash, Bash · 2 failed",
  );
});
