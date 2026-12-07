import assert from "node:assert/strict";
import { test } from "node:test";
import { installFakeDom, flush } from "../../../../../tests/support/fake-dom.mjs";
import { api } from "../../core/api.js";
import { computeLineDiff } from "../../components/diff-view.js";
import { buildToolTimeline, renderHistoricalTurn } from "./timeline.js";
import { mountStream } from "./stream.js";
import { turnStore } from "./turn-store.js";

test("buildToolTimeline patches only changed row, preserves focus/scrollTop, and avoids re-running computeLineDiff", () => {
  const { document, body } = installFakeDom();
  let diffCalls = 0;
  const timeline = buildToolTimeline({
    computeDiff: (oldText, newText) => {
      diffCalls += 1;
      return computeLineDiff(oldText, newText);
    },
  });
  body.append(timeline.node);

  timeline.addEvent({
    kind: "tool_call",
    id: "edit-1",
    name: "Edit",
    tool_kind: "edit",
    title: "Edit a.js",
    status: "in_progress",
    input: { path: "a.js", old_text: "old1", new_text: "new1" },
  });
  assert.equal(diffCalls, 1);

  const list = timeline.node.querySelector("ul");
  const editLi = list.children[0];
  const editSummary = editLi.querySelector("summary");
  editSummary.focus();
  list.scrollTop = 140;

  // Send 5 unrelated events -> editLi node identity, focus, scrollTop, and diffCalls must be preserved.
  for (let i = 1; i <= 5; i += 1) {
    timeline.addEvent({
      kind: "tool_call",
      id: `bash-${i}`,
      name: "Bash",
      tool_kind: "execute",
      title: `Cmd ${i}`,
      status: "running",
      input: { command: `echo ${i}` },
    });
    timeline.addEvent({
      kind: "tool_call_update",
      id: `bash-${i}`,
      ok: true,
      output: { text: `out ${i}`, exit_code: 0 },
    });
  }

  assert.equal(list.children[0], editLi, "Unchanged row must keep the same DOM node");
  assert.equal(diffCalls, 1, "computeLineDiff call count must not grow with unrelated events");
  assert.equal(list.scrollTop, 140, "list scrollTop must not reset on incremental updates");
  assert.equal(document.activeElement, editSummary, "Focus on unchanged row must remain intact");

  // Status-only update on edit-1 must also preserve focus and avoid recomputing diff
  timeline.addEvent({
    kind: "tool_call_update",
    id: "edit-1",
    status: "completed",
  });
  assert.equal(list.children[0], editLi);
  assert.equal(diffCalls, 1, "Status-only update must not re-run computeLineDiff");
  assert.equal(document.activeElement, editSummary, "Focus on updated row summary must be preserved");
  assert.ok(!editSummary.textContent.includes("null"), "Patched summary must not render literal null");
});

test("patchToolRow via timeline never renders literal 'null' in updated headers when optional summary parts are absent", () => {
  const { body } = installFakeDom();
  const timeline = buildToolTimeline();
  body.append(timeline.node);

  // tool_call without summary -> body-changed and body-unchanged updates must not inject "null" text nodes.
  timeline.addEvent({
    kind: "tool_call",
    id: "cmd-1",
    name: "Bash",
    tool_kind: "execute",
    title: "Run ls",
    status: "in_progress",
    input: { command: "ls" },
  });
  const li = timeline.node.querySelector("ul").children[0];
  const summaryEl = li.querySelector("summary");
  assert.ok(!summaryEl.textContent.includes("null"));

  // Status-only update (hits !bodyChanged branch in patchToolRow)
  timeline.addEvent({
    kind: "tool_call_update",
    id: "cmd-1",
    status: "running",
  });
  assert.ok(!summaryEl.textContent.includes("null"), "Status-only patch must not render 'null' for omitted summary");

  // Output update with summary equal to output.text (hits bodyChanged / isDetails branch in patchToolRow)
  timeline.addEvent({
    kind: "tool_call_update",
    id: "cmd-1",
    ok: true,
    summary: "file1.txt",
    output: { text: "file1.txt", exit_code: 0 },
  });
  assert.ok(!summaryEl.textContent.includes("null"), "Body-changed patch must not render 'null' when summary matches output.text");
  assert.ok(summaryEl.textContent.includes("Run ls"));
  assert.ok(summaryEl.textContent.includes("completed"));
  assert.ok(summaryEl.textContent.includes("exit 0"));
});

test("buildToolTimeline respects user toggle on Activity across live events and completion", async () => {
  installFakeDom();
  const main = document.createElement("main");
  document.body.append(main);
  turnStore._resetForTest();

  let ssePush;
  let sseClose;
  api.chatStream = async () => {
    const encoder = new TextEncoder();
    return new Response(new ReadableStream({
      start(controller) {
        ssePush = (text) => controller.enqueue(encoder.encode(text));
        sseClose = () => controller.close();
      },
    }), { status: 200, headers: { "x-kotoyose-turn-id": "t-toggle" } });
  };
  api.sessions = async () => ({ items: [], total: 0 });

  const chat = {
    conversationKey: "chat:toggle-test",
    sessionTitle: "Toggle",
    turns: [],
    attachments: [],
    textarea: Object.assign(document.createElement("textarea"), { value: "Go", style: {} }),
    selection: { mode: "alias", alias: "local-claude" },
    catalog: { aliases: [{ name: "local-claude" }] },
    requestModel: () => "local-claude",
    errorArea: document.createElement("div"),
    messagesEl: main,
    isAlive: () => true,
    syncSendButton() {},
    updateHeader() {},
    renderAttachments() {},
    shouldForkOnSend: () => false,
    scrollToBottom() {},
    loadSessions: async () => {},
  };
  mountStream(chat);
  await chat.submitMessage();
  await flush();

  // First tool event auto-opens Activity
  ssePush(`id: 0\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "tool_call", id: "t1", name: "Bash", title: "Step 1", input: { command: "ls" } })}\n\n`);
  await flush();
  const activity = main.all("details").find((d) => d.className.includes("chat-activity"));
  assert.equal(activity.open, true, "First tool event should auto-open Activity");

  // User collapses Activity
  activity.open = false;
  await activity.querySelector("summary").fire("click");
  await activity.fire("toggle");

  // Subsequent tool event must NOT snap Activity back open
  ssePush(`id: 1\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "tool_call", id: "t2", name: "Bash", title: "Step 2", input: { command: "pwd" } })}\n\n`);
  await flush();
  assert.equal(activity.open, false, "User-collapsed Activity must stay closed when more events arrive");

  // User re-opens Activity before completion
  activity.open = true;
  await activity.querySelector("summary").fire("click");
  await activity.fire("toggle");

  ssePush(`id: 2\ndata: ${JSON.stringify({ choices: [{ delta: { content: "Done" } }] })}\n\n`);
  ssePush("id: 3\ndata: [DONE]\n\n");
  sseClose();
  await flush();
  assert.equal(activity.open, true, "User-toggled Activity must not auto-collapse on completion");
  chat.streamCleanup();
  turnStore._resetForTest();
});

test("buildToolTimeline keeps Activity open on completion when a row is expanded and auto-collapses when none are", async () => {
  installFakeDom();
  const main = document.createElement("main");
  document.body.append(main);
  turnStore._resetForTest();

  let ssePush;
  let sseClose;
  api.chatStream = async () => {
    const encoder = new TextEncoder();
    return new Response(new ReadableStream({
      start(controller) {
        ssePush = (text) => controller.enqueue(encoder.encode(text));
        sseClose = () => controller.close();
      },
    }), { status: 200, headers: { "x-kotoyose-turn-id": "t-row-open" } });
  };
  api.sessions = async () => ({ items: [], total: 0 });

  const chat = {
    conversationKey: "chat:row-open",
    sessionTitle: "Row Open",
    turns: [],
    attachments: [],
    textarea: Object.assign(document.createElement("textarea"), { value: "Go", style: {} }),
    selection: { mode: "alias", alias: "local-claude" },
    catalog: { aliases: [{ name: "local-claude" }] },
    requestModel: () => "local-claude",
    errorArea: document.createElement("div"),
    messagesEl: main,
    isAlive: () => true,
    syncSendButton() {},
    updateHeader() {},
    renderAttachments() {},
    shouldForkOnSend: () => false,
    scrollToBottom() {},
    loadSessions: async () => {},
  };
  mountStream(chat);
  await chat.submitMessage();
  await flush();

  ssePush(`id: 0\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "tool_call", id: "t1", name: "Bash", title: "Step 1", input: { command: "ls" } })}\n\n`);
  await flush();

  const activity = main.all("details").find((d) => d.className.includes("chat-activity"));
  const rowDetails = activity.querySelector("ul").querySelector("details");
  rowDetails.open = true;
  await rowDetails.fire("toggle");

  ssePush(`id: 1\ndata: ${JSON.stringify({ choices: [{ delta: { content: "Done" } }] })}\n\n`);
  ssePush("id: 2\ndata: [DONE]\n\n");
  sseClose();
  await flush();
  assert.equal(activity.open, true, "Activity with expanded row must stay open on completion");
  chat.streamCleanup();
  turnStore._resetForTest();
});

test("thinking streams in non-mono div without duplicated placeholder in empty bubble", async () => {
  installFakeDom();
  const main = document.createElement("main");
  document.body.append(main);
  turnStore._resetForTest();

  let ssePush;
  let sseClose;
  api.chatStream = async () => {
    const encoder = new TextEncoder();
    return new Response(new ReadableStream({
      start(controller) {
        ssePush = (text) => controller.enqueue(encoder.encode(text));
        sseClose = () => controller.close();
      },
    }), { status: 200, headers: { "x-kotoyose-turn-id": "t-think-ui" } });
  };
  api.sessions = async () => ({ items: [], total: 0 });

  const chat = {
    conversationKey: "chat:think-ui",
    sessionTitle: "Think UI",
    turns: [],
    attachments: [],
    textarea: Object.assign(document.createElement("textarea"), { value: "Think", style: {} }),
    selection: { mode: "alias", alias: "local-claude" },
    catalog: { aliases: [{ name: "local-claude" }] },
    requestModel: () => "local-claude",
    errorArea: document.createElement("div"),
    messagesEl: main,
    isAlive: () => true,
    syncSendButton() {},
    updateHeader() {},
    renderAttachments() {},
    shouldForkOnSend: () => false,
    scrollToBottom() {},
    loadSessions: async () => {},
  };
  mountStream(chat);
  await chat.submitMessage();
  await flush();

  ssePush(`id: 0\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "thinking_delta", text: "Reasoning..." })}\n\n`);
  await flush();

  const thinking = main.all("details").find((d) => d.className.includes("chat-thinking"));
  const thinkingBody = thinking.all("div").find((d) => d.className.includes("chat-thinking-body"));
  assert.ok(thinkingBody, "Thinking body must render as a non-mono <div>, not <pre>");
  assert.ok(!thinkingBody.className.includes("mono"));
  assert.equal(thinking.querySelector("summary").textContent, "Thinking…");

  const bubble = main.all("div").find((d) => d.className.includes("chat-msg-bubble") && d.parent?.className.includes("chat-msg--assistant"));
  assert.equal(bubble.textContent, "", "Empty bubble must not duplicate Thinking… while Thinking block is shown");

  ssePush(`id: 1\ndata: ${JSON.stringify({ choices: [{ delta: { content: "Answer" } }] })}\n\n`);
  ssePush("id: 2\ndata: [DONE]\n\n");
  sseClose();
  await flush();
  assert.equal(thinking.querySelector("summary").textContent, "Thinking");
  chat.streamCleanup();
  turnStore._resetForTest();
});

test("renderHistoricalTurn uses merged counts, aria attributes, skips error/permission_request, and opens thinking-only history", async () => {
  installFakeDom();
  const loadToolEvents = async () => ({
    items: [
      { seq: 0, kind: "text_delta", payload: { type: "text_delta", text: "hi" } },
      { seq: 1, kind: "tool_call", payload: { type: "tool_call", id: "tc-1", name: "Bash", input: { command: "ls" } } },
      { seq: 2, kind: "permission_request", payload: { type: "permission_request", request_id: "r1", tool_call_id: "tc-1", title: "Approve" } },
      { seq: 3, kind: "tool_result", payload: { type: "tool_result", id: "tc-1", ok: true, output: { text: "ok", exit_code: 0 } } },
      { seq: 4, kind: "error", payload: { type: "error", message: "boom" } },
    ],
  });
  const nodes = renderHistoricalTurn({ id: 42, prompt: "Hi", response: "Done", model: "local" }, { loadEvents: loadToolEvents });
  const assistant = nodes[1];
  const btn = assistant.all("button").find((b) => b.className.includes("chat-events-toggle"));
  assert.equal(btn.getAttribute("aria-expanded"), "false");
  assert.ok(btn.getAttribute("aria-controls"));

  await btn.fire("click");
  await flush();
  assert.equal(btn.textContent, "Activity (1)", "Activity button must show merged row count, not raw DB row count");
  assert.equal(btn.getAttribute("aria-expanded"), "true");
  assert.equal(assistant.all("li").filter((li) => li.className.includes("chat-activity-item")).length, 1);

  // Thinking-only history opens Thinking directly and labels button Thinking
  const loadThinkingEvents = async () => ({
    items: [
      { seq: 0, kind: "thinking_delta", payload: { type: "thinking_delta", text: "Only thought" } },
    ],
  });
  const thinkNodes = renderHistoricalTurn({ id: 43, prompt: "Think", response: "Ok", model: "local" }, { loadEvents: loadThinkingEvents });
  const thinkAssistant = thinkNodes[1];
  const thinkBtn = thinkAssistant.all("button").find((b) => b.className.includes("chat-events-toggle"));
  await thinkBtn.fire("click");
  await flush();
  assert.equal(thinkBtn.textContent, "Thinking");
  const thinkingDetails = thinkAssistant.all("details").find((d) => d.className.includes("chat-thinking"));
  assert.equal(thinkingDetails.open, true, "Thinking-only history must open Thinking block on click");
});

test("renderHistoricalTurn shows upfront one-line summary, lazy rows on expand, auto-opens failed tools, treats cancelled as Stopped, reconstructs paragraph breaks, and labels empty response", async () => {
  installFakeDom();

  // 1. Upfront one-line summary with lazy rows on expand (F1: block boundaries split paragraphs)
  const items = [
    { seq: 0, kind: "text_delta", payload: { type: "text_delta", text: "First part.", block: "b1" } },
    { seq: 1, kind: "tool_call", payload: { type: "tool_call", id: "h1", name: "Read", kind: "read", input: { file_path: "a.txt" } } },
    { seq: 2, kind: "tool_result", payload: { type: "tool_result", id: "h1", ok: true, output: { text: "contents" } } },
    { seq: 3, kind: "tool_call", payload: { type: "tool_call", id: "h2", name: "Bash", kind: "execute", input: { command: "ls" } } },
    { seq: 4, kind: "tool_result", payload: { type: "tool_result", id: "h2", ok: true, output: { text: "ok", exit_code: 0 } } },
    { seq: 5, kind: "text_delta", payload: { type: "text_delta", text: "Second part.", block: "b2" } },
  ];
  const nodes = renderHistoricalTurn(
    { id: 101, prompt: "Go", response: "First part.Second part.", model: "local", status: "completed" },
    { initialEvents: items },
  );
  const assistant = nodes[1];
  const activity = assistant.all("details").find((d) => d.className.includes("chat-activity"));
  assert.equal(activity.hidden, false, "Historical activity summary must be visible up front once events are cached");
  assert.equal(activity.open, false, "Successful historical activity starts collapsed");
  assert.ok(activity.querySelector("summary").textContent.includes("2 steps · Read, Bash"));
  assert.equal(activity.all("li").length, 0, "Row bodies must be materialized lazily on expand");

  // Reconstructed text splits First part. and Second part. into two paragraphs when block changes
  const paragraphs = assistant.all("p");
  assert.equal(paragraphs.length, 2, "Historical text with block boundary must render as two paragraphs");

  // Absent block in legacy history must NOT guess a paragraph break across tool events
  const legacyNodes = renderHistoricalTurn(
    { id: 100, prompt: "Legacy", response: "Part one.Part two.", model: "local", status: "completed" },
    {
      initialEvents: [
        { seq: 0, kind: "text_delta", payload: { type: "text_delta", text: "Part one." } },
        { seq: 1, kind: "tool_call", payload: { type: "tool_call", id: "leg-1", name: "Bash" } },
        { seq: 2, kind: "tool_result", payload: { type: "tool_result", id: "leg-1", ok: true } },
        { seq: 3, kind: "text_delta", payload: { type: "text_delta", text: "Part two." } },
      ],
    },
  );
  assert.equal(legacyNodes[1].all("p").length, 2, "Tool calls separate paragraphs in history without block IDs");

  // Expanding materializes rows
  activity.open = true;
  await activity.fire("toggle");
  assert.equal(activity.all("li").length, 2, "Expanding must materialize lazy tool rows");

  // 2. Failed tools auto-open and apply error accent
  const failNodes = renderHistoricalTurn(
    { id: 102, prompt: "Fail", response: "Oops", model: "local", status: "completed" },
    {
      initialEvents: [
        { seq: 0, kind: "tool_call", payload: { type: "tool_call", id: "f1", name: "Bash", input: { command: "false" } } },
        { seq: 1, kind: "tool_result", payload: { type: "tool_result", id: "f1", ok: false, output: { text: "err", exit_code: 1 } } },
      ],
    },
  );
  const failActivity = failNodes[1].all("details").find((d) => d.className.includes("chat-activity"));
  assert.equal(failActivity.open, true, "Activity with failed tools must auto-open");
  assert.ok(failActivity.className.includes("is-error"), "Activity with failed tools must carry error accent");

  // 3. Cancelled turn renders calm Stopped instead of red error
  const stoppedNodes = renderHistoricalTurn({
    id: 103,
    prompt: "Stop me",
    response: "",
    model: "local",
    status: "failed",
    error_message: "turn cancelled",
  });
  const stoppedAssistant = stoppedNodes[1];
  assert.ok(stoppedAssistant.textContent.includes("Stopped"), "Cancelled turn must render calm Stopped");
  assert.equal(stoppedAssistant.all("p").filter((p) => p.className.includes("error")).length, 0, "Cancelled turn must not render red error line");

  // 4. Empty completed response renders "(empty response)"
  const emptyNodes = renderHistoricalTurn({
    id: 104,
    prompt: "Nothing",
    response: "",
    model: "local",
    status: "completed",
  });
  assert.ok(emptyNodes[1].textContent.includes("(empty response)"), "Empty historical response must show '(empty response)'");

  // 5. F2: Historical stopped/failed turn with unclosed tool_call renders stopped, never "1 running"
  const stoppedOpenNodes = renderHistoricalTurn(
    { id: 105, prompt: "Sleep", response: "", model: "local", status: "failed", error_message: "turn cancelled" },
    {
      initialEvents: [
        { seq: 0, kind: "tool_call", payload: { type: "tool_call", id: "open-1", name: "Bash", kind: "execute", status: "in_progress", input: { command: "sleep 20" } } },
      ],
    },
  );
  const stoppedActivity = stoppedOpenNodes[1].all("details").find((d) => d.className.includes("chat-activity"));
  assert.ok(!stoppedActivity.querySelector("summary").textContent.includes("running"), "Stopped historical turn must not show '1 running'");
  assert.ok(stoppedActivity.querySelector("summary").textContent.includes("1 stopped"));
  stoppedActivity.open = true;
  await stoppedActivity.fire("toggle");
  const openRowSummary = stoppedActivity.querySelector("ul").querySelector("summary");
  assert.ok(openRowSummary.textContent.includes("stopped"), "Open tool row on stopped turn must display 'stopped'");
  assert.ok(!openRowSummary.textContent.includes("running"), "Open tool row on stopped turn must not display 'running'");
});

test("F2 live: stopping or failing a turn with an open tool call transitions row and summary from running to stopped", async () => {
  installFakeDom();
  const main = document.createElement("main");
  document.body.append(main);
  turnStore._resetForTest();

  let ssePush;
  let sseClose;
  api.chatStream = async () => {
    const encoder = new TextEncoder();
    return new Response(new ReadableStream({
      start(controller) {
        ssePush = (text) => controller.enqueue(encoder.encode(text));
        sseClose = () => controller.close();
      },
    }), { status: 200, headers: { "x-kotoyose-turn-id": "t-open-stop" } });
  };
  api.sessions = async () => ({ items: [], total: 0 });

  const chat = {
    conversationKey: "chat:open-stop",
    sessionTitle: "Open Stop",
    turns: [],
    attachments: [],
    textarea: Object.assign(document.createElement("textarea"), { value: "Run sleep", style: {} }),
    selection: { mode: "alias", alias: "local-claude" },
    catalog: { aliases: [{ name: "local-claude" }] },
    requestModel: () => "local-claude",
    errorArea: document.createElement("div"),
    messagesEl: main,
    isAlive: () => true,
    syncSendButton() {},
    updateHeader() {},
    renderAttachments() {},
    shouldForkOnSend: () => false,
    scrollToBottom() {},
    loadSessions: async () => {},
  };
  mountStream(chat);
  await chat.submitMessage();
  await flush();

  ssePush(`id: 0\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "tool_call", id: "t-open", name: "Bash", tool_kind: "execute", status: "in_progress", input: { command: "sleep 20" } })}\n\n`);
  await flush();

  const activity = main.all("details").find((d) => d.className.includes("chat-activity"));
  assert.ok(activity.querySelector("summary").textContent.includes("1 running"));

  ssePush(`id: 1\ndata: ${JSON.stringify({ error: { code: "cancelled", message: "turn cancelled" } })}\n\n`);
  sseClose();
  await flush();

  assert.ok(!activity.querySelector("summary").textContent.includes("running"), "Live stopped turn must clear '1 running'");
  assert.ok(activity.querySelector("summary").textContent.includes("1 stopped"));
  const rowSummary = activity.querySelector("ul").querySelector("summary");
  assert.ok(rowSummary.textContent.includes("stopped"));
  assert.ok(!rowSummary.textContent.includes("running"));
  chat.streamCleanup();
  turnStore._resetForTest();
});

test("stored subagent_progress events rebuild one delegate row with Open and Save as alias after a reload", async () => {
  installFakeDom();
  const stored = (seq, payload) => ({ seq, kind: "subagent_progress", payload: { type: "subagent_progress", ...payload } });
  const nodes = renderHistoricalTurn(
    { id: 201, prompt: "Delegate", response: "ok", model: "local", status: "completed" },
    {
      initialEvents: [
        stored(0, { id: "delegate:child-key", alias: "helper", status: "in_progress", summary: null, conversation_key: "child-key", compose: { engine: "sol", place: "home" } }),
        stored(1, { id: "delegate:child-key", alias: "helper", status: "completed", summary: "done", conversation_key: "child-key", compose: { engine: "sol", place: "home" } }),
      ],
    },
  );
  const activity = nodes[1].all("details").find((d) => d.className.includes("chat-activity"));
  activity.open = true;
  await activity.fire("toggle");
  const rows = activity.querySelectorAll("li");
  assert.equal(rows.length, 1, "latest status per delegate id collapses to a single row");
  const links = rows[0].all("a");
  const open = links.find((a) => a.textContent === "Open");
  assert.ok(open, "Open link comes from conversation_key");
  assert.ok(String(open.getAttribute?.("href") ?? open.href).includes("child-key"));
  assert.ok(links.some((a) => a.textContent === "Save as alias"));
  assert.ok(rows[0].textContent.includes("completed") || rows[0].textContent.includes("Completed"));
});

test("renderHistoricalTurn hides agent-notification blocks, shows notice dividers, and overlays async subagent status", async () => {
  installFakeDom();
  const noticeXml = "<agent-notification>\n<task-id>t1</task-id>\n<agent>writer</agent>\n<status>completed</status>\n<result>Done</result>\n</agent-notification>";

  // 1. Wake turn: no user bubble, renders notice divider before assistant bubble
  const wakeNodes = renderHistoricalTurn({
    id: 301,
    prompt: noticeXml,
    response: "Proceeding with next step.",
    model: "local",
    status: "completed",
    metadata: {
      turn_origin: "wake",
      wake_notices: [{ task_id: "t1", agent: "writer", status: "completed" }],
      messages: [{ role: "user", content: noticeXml }],
    },
  });
  assert.equal(wakeNodes.filter((n) => n.className.includes("chat-msg--user")).length, 0);
  const wakeDivider = wakeNodes.find((n) => n.className.includes("chat-notice-divider"));
  assert.ok(wakeDivider, "Wake turn must render a notice divider");
  assert.match(wakeDivider.textContent, /writer/);
  assert.match(wakeDivider.textContent, /auto-resumed/i);

  // 2. Owner send with attached notice: renders divider, user bubble without XML, and assistant bubble
  const attachedNodes = renderHistoricalTurn({
    id: 302,
    prompt: `${noticeXml}\n\nPlease review this.`,
    response: "Reviewing.",
    model: "local",
    status: "completed",
    metadata: {
      wake_notices: [{ task_id: "t1", agent: "writer", status: "completed" }],
      messages: [{ role: "user", content: `${noticeXml}\n\nPlease review this.` }],
    },
  });
  const userBubble = attachedNodes.find((n) => n.className.includes("chat-msg--user"));
  assert.ok(userBubble, "Owner send with attached notices must keep user bubble");
  assert.ok(userBubble.textContent.includes("Please review this."));
  assert.ok(!userBubble.textContent.includes("<agent-notification>"));
  assert.ok(!userBubble.textContent.includes("Done"));
  const sendDivider = attachedNodes.find((n) => n.className.includes("chat-notice-divider"));
  assert.ok(sendDivider);
  assert.match(sendDivider.textContent, /Sent with/);

  // 3. Async subagent row stays active when parent turn failed/stopped, and syncAgents overlays latest status
  const stored = (seq, payload) => ({ seq, kind: "subagent_progress", payload: { type: "subagent_progress", ...payload } });
  const asyncTurnNodes = renderHistoricalTurn(
    { id: 303, prompt: "Start bg", response: "", model: "local", status: "failed", error_message: "turn cancelled" },
    {
      initialEvents: [
        stored(0, { id: "delegate:bg-1", alias: "researcher", mode: "async", status: "in_progress", conversation_key: "bg-1" }),
      ],
    },
  );
  const assistant = asyncTurnNodes[asyncTurnNodes.length - 1];
  const activity = assistant.all("details").find((d) => d.className.includes("chat-activity"));
  assert.ok(activity.querySelector("summary").textContent.includes("1 running"));

  assistant.syncAgents([{ conversation_id: "bg-1", status: "completed", error: null }]);
  assert.ok(!activity.querySelector("summary").textContent.includes("running"));
  activity.open = true;
  await activity.fire("toggle");
  const rowText = activity.querySelector("ul").querySelector("li").textContent;
  assert.ok(rowText.includes("completed"));
});
