import assert from "node:assert/strict";
import { test } from "node:test";
import {
  OUTPUT_PREVIEW_LINES,
  SUMMARY_MAX_CHARS,
  TERMINAL_OPEN_TOOL_STATUS,
  TOOL_NAME_LABELS,
  appendTextDelta,
  createTextBlockState,
  extractToolHeaderDetail,
  finalizeToolEntryForTurnStatus,
  formatActivitySummary,
  formatHeaderSummary,
  formatToolTitle,
  formatToolLabel,
  formatToolStatus,
  isEntryActive,
  isEntryFailed,
  isEntryStopped,
  isIgnoredTimelineEvent,
  isThinkingEvent,
  markTextBlockStart,
  mergeToolEntry,
  normalizeToolEvent,
  overlayAgentEntry,
  reconstructTextFromEvents,
  resolveToolKind,
  shouldShowKindBadge,
  splitPreviewLines,
  stripShellWrapper,
} from "./tool-event.js";
import * as toolEventExports from "./tool-event.js";
import { TURN_STATUS } from "./turn-status.js";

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

test("F1: text block helpers and reconstructTextFromEvents agree across live text_block_start and history block changes", () => {
  assert.equal("TEXT_BREAK_EVENT_KINDS" in toolEventExports, false, "TEXT_BREAK_EVENT_KINDS must be removed");

  // Live path via markTextBlockStart + appendTextDelta
  let live = createTextBlockState();
  live = appendTextDelta(live, "Checking files.");
  live = markTextBlockStart(live);
  live = appendTextDelta(live, "Both failed.");
  assert.equal(live.text, "Checking files.\n\nBoth failed.");

  // Already ending with newline -> no extra blank line
  let nlState = createTextBlockState();
  nlState = appendTextDelta(nlState, "in order.\n");
  nlState = markTextBlockStart(nlState);
  nlState = appendTextDelta(nlState, "Both failed.");
  assert.equal(nlState.text, "in order.\nBoth failed.");

  // History path: block change from one non-null value to another starts a new paragraph
  const withBlocks = reconstructTextFromEvents([
    { kind: "text_delta", payload: { type: "text_delta", text: "Checking ", block: "b1" } },
    { kind: "text_delta", payload: { type: "text_delta", text: "files.", block: "b1" } },
    { kind: "tool_call", payload: { type: "tool_call", id: "c1", name: "Bash" } },
    { kind: "tool_result", payload: { type: "tool_result", id: "c1", ok: false } },
    { kind: "text_delta", payload: { type: "text_delta", text: "Both failed.", block: "b2" } },
  ]);
  assert.equal(withBlocks, live.text, "History block boundary must match live text_block_start output");

  // History path: same block across a tool event does NOT split mid-sentence
  const sameBlock = reconstructTextFromEvents([
    { kind: "text_delta", payload: { type: "text_delta", text: "No such file ", block: "b1" } },
    { kind: "tool_call", payload: { type: "tool_call", id: "c1", name: "commandExecution" } },
    { kind: "text_delta", payload: { type: "text_delta", text: "or directory.", block: "b1" } },
  ]);
  assert.equal(sameBlock, "No such file or directory.");

  // History path: a tool call separates implicit text blocks.
  const legacyNoBlock = reconstructTextFromEvents([
    { kind: "text_delta", payload: { type: "text_delta", text: "First." } },
    { kind: "tool_call", payload: { type: "tool_call", id: "c1", name: "Bash" } },
    { kind: "tool_result", payload: { type: "tool_result", id: "c1", ok: true } },
    { kind: "text_delta", payload: { type: "text_delta", text: "Second." } },
  ]);
  assert.equal(legacyNoBlock, "First.\n\nSecond.");
});

test("F2: finalizeToolEntryForTurnStatus marks still-open tools as stopped on stopped/failed turns", () => {
  assert.equal(TERMINAL_OPEN_TOOL_STATUS[TURN_STATUS.STOPPED], "stopped");
  assert.equal(TERMINAL_OPEN_TOOL_STATUS[TURN_STATUS.FAILED], "stopped");

  const openTool = mergeToolEntry({}, normalizeToolEvent({
    kind: "tool_call",
    id: "tc-open",
    name: "Bash",
    tool_kind: "execute",
    input: { command: "sleep 20" },
  }));
  assert.equal(isEntryActive(openTool), true);

  const stopped = finalizeToolEntryForTurnStatus(openTool, TURN_STATUS.STOPPED);
  assert.equal(stopped.status, "stopped");
  assert.equal(isEntryActive(stopped), false);
  assert.equal(isEntryStopped(stopped), true);
  assert.equal(formatActivitySummary([stopped]), "1 step · Bash · 1 stopped");

  const onFailed = finalizeToolEntryForTurnStatus(openTool, TURN_STATUS.FAILED);
  assert.equal(onFailed.status, "stopped");

  // Already-completed tool must stay completed
  const doneTool = mergeToolEntry(openTool, normalizeToolEvent({
    kind: "tool_result",
    id: "tc-open",
    ok: true,
    output: { text: "ok", exit_code: 0 },
  }));
  assert.equal(finalizeToolEntryForTurnStatus(doneTool, TURN_STATUS.STOPPED).status, "completed");
});

test("F3: Codex item types map to human labels and duplicate long commands are dropped from header detail", () => {
  assert.equal(TOOL_NAME_LABELS.commandexecution, "Command");
  assert.equal(formatToolLabel({ toolName: "commandExecution", toolKind: "execute" }), "Command");
  assert.equal(formatToolLabel({ toolName: "fileChange", toolKind: "edit" }), "Edit");
  assert.equal(formatToolLabel({ toolName: "mcpToolCall" }), "MCP tool");
  assert.equal(formatToolLabel({ toolName: "webSearch" }), "Web search");
  assert.equal(
    formatActivitySummary([
      { toolName: "commandExecution", toolKind: "execute", status: "failed" },
      { toolName: "commandExecution", toolKind: "execute", status: "failed" },
      { toolName: "commandExecution", toolKind: "execute", status: "failed" },
      { toolName: "commandExecution", toolKind: "execute", status: "completed" },
    ]),
    "4 steps · Command, Command, Command, Command · 3 failed",
  );

  // Long command (> SUMMARY_MAX_CHARS) matching title (even with shell wrapper or clamped summary) must return null
  const longCmd = "ls /tmp/agent-workspace/example-project-harness-server/0123abcd-4567-89ef-0123-456789abcdef/scratchpad/visual-check/round2/work";
  assert.ok(longCmd.length > SUMMARY_MAX_CHARS);
  const codexRow = {
    toolKind: "execute",
    toolName: "commandExecution",
    title: `/usr/bin/zsh -lc '${longCmd}'`,
    input: { command: `/usr/bin/zsh -lc '${longCmd}'` },
    summary: `${longCmd.slice(0, SUMMARY_MAX_CHARS - 1)}…`,
  };
  assert.equal(extractToolHeaderDetail(codexRow), null, "Must drop detail when command equals title even past SUMMARY_MAX_CHARS");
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

test("delegate_progress_merges_by_id_and_keeps_latest_summary", () => {
  const first = normalizeToolEvent({
    kind: "subagent_progress", id: "delegate:child", alias: "reviewer",
    summary: "Starting", status: "in_progress", conversation_key: "child",
    compose: { model: "claude/sol", effort: "high", place: "home" },
  });
  const latest = normalizeToolEvent({
    kind: "subagent_progress", payload: { id: first.id, summary: "Reviewed", status: "completed" },
  });
  const row = mergeToolEntry(mergeToolEntry({}, first), latest);
  assert.equal(row.id, "delegate:child");
  assert.equal(row.summary, "Reviewed");
  assert.equal(row.status, "completed");
  assert.equal(row.conversationKey, "child");
  assert.equal(formatToolTitle(row, { models: [{ model_ref: "claude/sol", label: "Sonnet" }] }), "Sonnet · — · home · high");
  assert.deepEqual(row.compose, { model: "claude/sol", effort: "high", place: "home" });
});

test("an async subagent row stays running when the parent turn ends", () => {
  const asyncRow = mergeToolEntry({}, normalizeToolEvent({
    kind: "subagent_progress",
    id: "delegate:child-async",
    alias: "researcher",
    status: "in_progress",
    mode: "async",
    conversation_key: "child-async",
  }));
  assert.equal(asyncRow.mode, "async");
  assert.equal(isEntryActive(asyncRow), true);

  const onStopped = finalizeToolEntryForTurnStatus(asyncRow, TURN_STATUS.STOPPED);
  assert.equal(onStopped.status, "in_progress");
  assert.equal(isEntryActive(onStopped), true);

  const onFailed = finalizeToolEntryForTurnStatus(asyncRow, TURN_STATUS.FAILED);
  assert.equal(onFailed.status, "in_progress");
  assert.equal(isEntryActive(onFailed), true);

  const onCompleted = finalizeToolEntryForTurnStatus(asyncRow, TURN_STATUS.COMPLETED);
  assert.equal(onCompleted.status, "in_progress");
  assert.equal(isEntryActive(onCompleted), true);
});

test("a sync subagent row is stopped with its parent turn", () => {
  const syncRow = mergeToolEntry({}, normalizeToolEvent({
    kind: "subagent_progress",
    id: "delegate:child-sync",
    alias: "helper",
    status: "in_progress",
    mode: "sync",
    conversation_key: "child-sync",
  }));
  assert.equal(syncRow.mode, "sync");
  assert.equal(finalizeToolEntryForTurnStatus(syncRow, TURN_STATUS.STOPPED).status, "stopped");
  assert.equal(finalizeToolEntryForTurnStatus(syncRow, TURN_STATUS.FAILED).status, "stopped");

  const legacyRow = mergeToolEntry({}, normalizeToolEvent({
    kind: "subagent_progress",
    id: "delegate:child-legacy",
    alias: "legacy",
    status: "in_progress",
    conversation_key: "child-legacy",
  }));
  assert.equal(finalizeToolEntryForTurnStatus(legacyRow, TURN_STATUS.STOPPED).status, "stopped");
  assert.equal(finalizeToolEntryForTurnStatus(legacyRow, TURN_STATUS.FAILED).status, "stopped");
});

test("overlayAgentEntry restores the pre-overlay summary once the agent leaves running", () => {
  const base = mergeToolEntry({}, normalizeToolEvent({
    kind: "subagent_progress", id: "delegate:overlay", alias: "writer",
    summary: "Starting", status: "in_progress", conversation_key: "overlay",
  }));
  const running = overlayAgentEntry(base, {
    conversation_id: "overlay", status: "running", tool: { title: "Bash", status: "in_progress" },
  });
  assert.equal(running.summary, "Bash — running");

  const completed = overlayAgentEntry(running, { conversation_id: "overlay", status: "completed" });
  assert.equal(completed.status, "completed");
  assert.equal(completed.summary, "Starting", "the stale tool line must not survive completion");

  const failed = overlayAgentEntry(running, { conversation_id: "overlay", status: "failed", error: "boom" });
  assert.equal(failed.status, "failed");
  assert.equal(failed.summary, "boom");

  const cancelled = overlayAgentEntry(running, { conversation_id: "overlay", status: "cancelled" });
  assert.equal(cancelled.status, "cancelled");
  assert.equal(cancelled.summary, "Starting");
});
