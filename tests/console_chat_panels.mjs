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
  api.handoffPreview = async () => ({ handoff_turns_included: 0, handoff_turns_total: 0, preview_bytes: 0, handoff_truncated: false });
}

function findTabs(root) {
  return root.all("button").filter((b) => b.getAttribute("role") === "tab");
}

function findPanels(root) {
  return root.all("div").filter((d) => d.getAttribute("role") === "tabpanel");
}

function findStatusBar(root) {
  return root.all("div").find((d) => d.className.includes("chat-status-bar"));
}

test("tabs_switch_views", async () => {
  resetMocks();
  api.sessionDetail = async () => ({
    title: "Tabs session",
    turns: [{ id: 10, prompt: "Hello", response: "Hi there", model: "local-claude", tokens_in: 12, tokens_out: 8 }],
  });

  const cleanup1 = await renderChat(main, { config, rest: ["chat:tabs-1"] });
  await flush();

  const tablist = main.all("div").find((d) => d.getAttribute("role") === "tablist");
  assert.ok(tablist, "Expected role=tablist");

  const tabs = findTabs(main);
  assert.deepEqual(tabs.map((t) => t.textContent), ["Chat", "Trajectory", "Context"]);
  assert.equal(tabs[0].getAttribute("aria-selected"), "true");
  assert.equal(tabs[1].getAttribute("aria-selected"), "false");
  assert.equal(tabs[2].getAttribute("aria-selected"), "false");

  const panels = findPanels(main);
  assert.equal(panels.length, 3, "Expected 3 role=tabpanel elements");
  assert.equal(panels[0].hidden, false);
  assert.equal(panels[1].hidden, true);
  assert.equal(panels[2].hidden, true);

  // Switch to Trajectory by click
  await tabs[1].fire("click");
  await flush();
  assert.equal(tabs[1].getAttribute("aria-selected"), "true");
  assert.equal(tabs[0].getAttribute("aria-selected"), "false");
  assert.equal(panels[0].hidden, true);
  assert.equal(panels[1].hidden, false);
  assert.equal(panels[2].hidden, true);

  // ArrowRight moves to Context with focus
  await tabs[1].fire("keydown", { key: "ArrowRight", preventDefault() {} });
  await flush();
  assert.equal(tabs[2].getAttribute("aria-selected"), "true");
  assert.equal(document.activeElement, tabs[2]);
  assert.equal(panels[2].hidden, false);
  assert.equal(panels[1].hidden, true);

  // ArrowLeft moves back to Trajectory
  await tabs[2].fire("keydown", { key: "ArrowLeft", preventDefault() {} });
  await flush();
  assert.equal(tabs[1].getAttribute("aria-selected"), "true");
  assert.equal(document.activeElement, tabs[1]);

  // Tab selection persists in sessionStorage per conversation
  cleanup1();
  const cleanup2 = await renderChat(main, { config, rest: ["chat:tabs-1"] });
  await flush();
  const restoredTabs = findTabs(main);
  assert.equal(restoredTabs[1].getAttribute("aria-selected"), "true", "Trajectory tab must restore from sessionStorage");
  assert.equal(findPanels(main)[1].hidden, false);
  cleanup2();

  // Different conversation defaults to Chat
  const cleanup3 = await renderChat(main, { config, rest: ["chat:tabs-other"] });
  await flush();
  assert.equal(findTabs(main)[0].getAttribute("aria-selected"), "true");
  cleanup3();
});

test("status_bar_metrics_from_turns", async () => {
  resetMocks();
  api.sessionDetail = async () => ({
    title: "Metrics session",
    turns: [
      {
        id: 21,
        prompt: "Step 1",
        response: "Done 1",
        model: "local-claude",
        received_at: "2026-12-02T10:00:00Z",
        duration_ms: 1200,
        tokens_in: 100,
        tokens_out: 50,
      },
      {
        id: 22,
        prompt: "Step 2",
        response: "Done 2",
        model: "local-claude",
        received_at: "2026-12-02T10:01:00Z",
        started_at: 10000,
        first_token_at: 11000,
        finished_at: 13000,
        duration_ms: 3000,
        metrics: { ttft_ms: 1000, tokens_per_second: 20, estimated: false },
        tokens_in: 10,
        tokens_out: 40,
      },
    ],
  });
  const eventsMap = {
    21: [
      { seq: 0, kind: "turn_started", payload: { type: "turn_started", context_breakdown: { system_prompt_tokens: 100, skills_tokens: 20, sandbox_tokens: 5, mcp_servers: ["fs"] } } },
      { seq: 1, kind: "tool_call", payload: { type: "tool_call", id: "c1", name: "Read", kind: "read", title: "Read a.js" } },
      { seq: 2, kind: "tool_result", payload: { type: "tool_result", id: "c1", ok: true } },
      { seq: 3, kind: "usage", payload: { type: "usage", prompt_tokens: 100, completion_tokens: 50, cache_read_tokens: 0, cache_write_tokens: 100, context_tokens: 200, context_window: 1000 } },
    ],
    22: [
      { seq: 0, kind: "turn_started", payload: { type: "turn_started", context_breakdown: { system_prompt_tokens: 120, skills_tokens: 30, sandbox_tokens: 10, mcp_servers: ["fs", "git"] } } },
      { seq: 1, kind: "tool_call", payload: { type: "tool_call", id: "c2", name: "Bash", kind: "execute", title: "Run tests" } },
      { seq: 2, kind: "tool_call", payload: { type: "tool_call", id: "c3", name: "Edit", kind: "edit", title: "Edit a.js" } },
      { seq: 3, kind: "usage", payload: { type: "usage", context_tokens: 450, context_window: 1000 } },
      { seq: 4, kind: "usage", payload: { type: "usage", prompt_tokens: 10, completion_tokens: 40, cache_read_tokens: 200, cache_write_tokens: 0 } },
    ],
  };
  api.interactionEvents = async (id) => ({ items: eventsMap[id] || [] });

  const cleanup = await renderChat(main, { config, rest: ["chat:metrics-1"] });
  await flush();

  const bar = findStatusBar(main);
  assert.ok(bar, "Expected status bar under composer");
  const text = bar.textContent;
  assert.ok(text.includes("2 turns · 3 steps"), `Expected '2 turns · 3 steps' in '${text}'`);
  assert.ok(text.includes("20.0 tok/s"), `Expected '20.0 tok/s' in '${text}'`);
  assert.ok(text.includes("500 tokens"), `Expected '500 tokens' in '${text}'`);
  assert.ok(text.includes("cache 49%"), `Expected 'cache 49%' in '${text}'`);
  assert.ok(text.includes("◔ 45%"), `Expected '◔ 45%' in '${text}'`);

  // Context tab shows ring, 450 / 1,000, breakdown rows, MCP servers, and remainder 290
  const contextTab = findTabs(main)[2];
  await contextTab.fire("click");
  await flush();
  const contextPanel = findPanels(main)[2];
  assert.ok(contextPanel.textContent.includes("450 / 1,000"));
  assert.ok(contextPanel.textContent.includes("System prompt"));
  assert.ok(contextPanel.textContent.includes("Skills"));
  assert.ok(contextPanel.textContent.includes("Sandbox note"));
  assert.ok(contextPanel.textContent.includes("MCP servers"));
  assert.ok(contextPanel.textContent.includes("fs"));
  assert.ok(contextPanel.textContent.includes("git"));
  assert.ok(contextPanel.textContent.includes("size unknown"));
  assert.ok(contextPanel.textContent.includes("Conversation and CLI internals"));
  assert.ok(contextPanel.textContent.includes("290"));
  cleanup();
});

test("context_unknown_shows_dash", async () => {
  resetMocks();
  api.sessionDetail = async () => ({
    title: "Unknown context",
    turns: [{ id: 31, prompt: "Hi", response: "Hello", model: "local-claude", tokens_in: 25, tokens_out: 15 }],
  });
  api.interactionEvents = async () => ({
    items: [
      { seq: 0, kind: "turn_started", payload: { type: "turn_started", context_breakdown: { system_prompt_tokens: 80, skills_tokens: 0, sandbox_tokens: 10, mcp_servers: [] } } },
      // context_tokens known, context_window absent (e.g., Claude driver)
      { seq: 1, kind: "usage", payload: { type: "usage", prompt_tokens: 25, completion_tokens: 15, context_tokens: 200 } },
    ],
  });

  const cleanup = await renderChat(main, { config, rest: ["chat:unknown-ctx"] });
  await flush();

  const bar = findStatusBar(main);
  assert.ok(bar.textContent.includes("◔ —"), `Expected '◔ —' in '${bar.textContent}'`);
  assert.ok(!bar.textContent.includes("tok/s"), "tok/s must be hidden when elapsed/timestamps unknown");
  assert.ok(!bar.textContent.includes("cache"), "cache % must be hidden when cache fields unknown");

  await findTabs(main)[2].fire("click");
  await flush();
  const contextPanel = findPanels(main)[2];
  const primary = contextPanel.all("div").find((d) => d.className.includes("chat-context-numbers"));
  assert.equal(primary?.textContent, "200 / —", "Context numbers must show known context_tokens / — when window is unknown");
  assert.match(contextPanel.textContent, /window unknown/i, "Must explain context window is unknown");
  // Conversation and CLI internals is still computed when context_tokens is known: 200 - (80+0+10) = 110
  assert.ok(contextPanel.textContent.includes("Conversation and CLI internals"));
  assert.ok(contextPanel.textContent.includes("110"));
  cleanup();
});

test("trajectory_inspector_shows_diff", async () => {
  resetMocks();
  api.sessionDetail = async () => ({
    title: "Diff trajectory",
    turns: [{
      id: 41,
      prompt: "Patch main.rs",
      response: "Patched.",
      model: "local-claude",
      received_at: "2026-12-02T10:05:00Z",
      duration_ms: 2100,
      tokens_in: 120,
      tokens_out: 60,
    }],
  });
  api.interactionEvents = async () => ({
    items: [
      {
        seq: 0,
        kind: "tool_call",
        created_at: "2026-12-02T10:05:01Z",
        tool_name: "Edit",
        payload: {
          type: "tool_call",
          id: "tc-edit",
          name: "Edit",
          kind: "edit",
          title: "Edit src/main.rs",
          status: "in_progress",
          input: { path: "src/main.rs", old_text: "old_fn()", new_text: "new_fn()" },
        },
      },
      {
        seq: 1,
        kind: "tool_result",
        created_at: "2026-12-02T10:05:02Z",
        tool_name: "Edit",
        summary: "Updated src/main.rs",
        payload: {
          type: "tool_result",
          id: "tc-edit",
          ok: true,
          summary: "Updated src/main.rs",
          output: { diffs: [{ path: "src/main.rs", old_text: "old_fn()", new_text: "new_fn()" }] },
        },
      },
    ],
  });

  const cleanup = await renderChat(main, { config, rest: ["chat:traj-diff"] });
  await flush();

  await findTabs(main)[1].fire("click");
  await flush();

  const trajPanel = findPanels(main)[1];
  assert.ok(trajPanel.textContent.includes("local-claude"), "Turn header must show model");
  assert.ok(trajPanel.textContent.includes("2.1s"), "Turn header must show duration");

  const rows = trajPanel.all("button").filter((b) => b.className.includes("chat-traj-row"));
  assert.equal(rows.length, 1, "Trajectory must merge tool_call and tool_result with the same id into one row");
  assert.ok(rows[0].textContent.includes("completed"), "Merged trajectory row must show status");
  assert.ok(!rows[0].textContent.includes("1.0s"), "Gap-derived duration from arrival timestamps must be omitted");

  // Select the merged tool row and verify inspector opens with Task 10 diff renderer
  await rows[0].fire("click");
  await flush();
  assert.equal(rows[0].getAttribute("aria-pressed"), "true");

  const inspector = trajPanel.all("aside")[0];
  assert.ok(inspector && !inspector.hidden, "Selecting a row must open the inspector");
  assert.ok(inspector.all("div").some((d) => d.className.includes("diff-line--remove") && d.textContent.includes("old_fn()")));
  assert.ok(inspector.all("div").some((d) => d.className.includes("diff-line--add") && d.textContent.includes("new_fn()")));
  assert.ok(inspector.textContent.includes("src/main.rs"));
  assert.ok(inspector.textContent.includes("120 → 60"), "Inspector must show usage");

  // Closing the inspector hides it and clears aria-pressed
  const closeBtn = inspector.all("button").find((b) => b.getAttribute("aria-label") === "Close inspector");
  assert.ok(closeBtn);
  await closeBtn.fire("click");
  await flush();
  assert.equal(inspector.hidden, true);
  assert.equal(rows[0].getAttribute("aria-pressed"), "false");
  cleanup();
});

test("live_turn_merges_usage_context_and_updates_status_and_trajectory", async () => {
  resetMocks();
  const encoder = new TextEncoder();
  const frames = [
    { object: "kotoyose.event", kind: "turn_started", turn_id: "t-live-1", conversation_key: "chat:live-1", context_breakdown: { system_prompt_tokens: 150, skills_tokens: 50, sandbox_tokens: 0, mcp_servers: ["docs"] } },
    { object: "kotoyose.event", kind: "thinking_delta", text: "Checking " },
    { object: "kotoyose.event", kind: "thinking_delta", text: "files." },
    { object: "kotoyose.event", kind: "tool_call", id: "live-tc-1", name: "Bash", tool_kind: "execute", title: "Run ls", input: { command: "ls -la" } },
    { object: "kotoyose.event", kind: "tool_call_update", id: "live-tc-1", ok: true, output: { text: "README.md", exit_code: 0 } },
    { object: "kotoyose.event", kind: "usage", context_tokens: 600, context_window: 2000 },
    { choices: [{ delta: { content: "Done." } }] },
    // Final usage omits context_tokens/context_window — must NOT erase them
    { object: "kotoyose.event", kind: "usage", prompt_tokens: 100, completion_tokens: 20, cache_read_tokens: 100, cache_write_tokens: 0 },
  ];
  const chunks = [
    ...frames.map((f, i) => `id: ${i}\ndata: ${JSON.stringify(f)}\n\n`),
    `id: ${frames.length}\ndata: [DONE]\n\n`,
  ].map((s) => encoder.encode(s));
  let idx = 0;
  api.chatStream = async () => ({
    headers: new Map([["x-kotoyose-turn-id", "t-live-1"]]),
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
  });

  const cleanup = await renderChat(main, { config, rest: [] });
  await flush();

  const ta = main.all("textarea")[0];
  ta.value = "Check directory";
  await ta.fire("input");
  await main.all("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();

  const bar = findStatusBar(main);
  assert.ok(bar.textContent.includes("1 turn · 1 step"), `Got '${bar.textContent}'`);
  assert.ok(bar.textContent.includes("220 tokens"), `Got '${bar.textContent}'`);
  assert.ok(bar.textContent.includes("cache 50%"), `Got '${bar.textContent}'`);
  assert.ok(bar.textContent.includes("◔ 30%"), `Context must survive final usage frame without context fields; got '${bar.textContent}'`);

  // Context tab shows 600 / 2,000, docs MCP, and remainder 400 (600 - 200)
  await findTabs(main)[2].fire("click");
  await flush();
  const ctxPanel = findPanels(main)[2];
  assert.ok(ctxPanel.textContent.includes("600 / 2,000"));
  assert.ok(ctxPanel.textContent.includes("docs"));
  assert.ok(ctxPanel.textContent.includes("400"));

  // Trajectory tab shows coalesced thinking and execute command in inspector
  await findTabs(main)[1].fire("click");
  await flush();
  const trajPanel = findPanels(main)[1];
  const rows = trajPanel.all("button").filter((b) => b.className.includes("chat-traj-row"));
  const thinkRows = rows.filter((r) => r.textContent.includes("thinking"));
  assert.equal(thinkRows.length, 1, "Adjacent thinking_delta frames must coalesce into one thinking row");
  const execRow = rows.find((r) => r.textContent.includes("Run ls"));
  assert.ok(execRow);
  await execRow.fire("click");
  await flush();
  const inspector = trajPanel.all("aside")[0];
  assert.ok(inspector.textContent.includes("$ ls -la"), "Inspector must reuse Task 10 execute renderer");
  cleanup();
});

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

test("three_sends_in_one_conversation_no_duplicate_bubbles_and_picker_closes_on_send_and_provisional_sidebar", async () => {
  resetMocks();
  let turnSeq = 0;
  let currentStream = null;
  api.chatStream = async () => {
    turnSeq += 1;
    currentStream = createControlledStream(`t-multi-${turnSeq}`);
    return currentStream.response;
  };

  const cleanup = await renderChat(main, { config, rest: [] });
  await flush();

  const engine = main.all("button").find((b) => b.getAttribute("data-selection") === "model");
  await engine.fire("click");
  assert.equal(engine.getAttribute("aria-expanded"), "true");

  const ta = main.all("textarea")[0];
  const form = main.all("form").at(-1);

  for (let i = 1; i <= 3; i += 1) {
    ta.value = `Message ${i}`;
    await ta.fire("input");
    await form.fire("submit", { preventDefault() {} });
    await flush();

    assert.equal(engine.getAttribute("aria-expanded"), "false");

    // C5: Provisional entry appears in sidebar while first turn runs
    if (i === 1) {
      const sidebarLinks = main.all("a").filter((a) => a.className.includes("chat-session-item"));
      assert.equal(sidebarLinks.length, 1, "New conversation must appear provisionally in sidebar while running");
      assert.ok(sidebarLinks[0].textContent.includes("Message 1"));
    }

    currentStream.push({ object: "kotoyose.event", kind: "turn_started", turn_id: `t-multi-${i}`, interaction_id: 100 + i, context_breakdown: { system_prompt_tokens: 50, skills_tokens: 0, sandbox_tokens: 0, mcp_servers: [] } }, 0);
    currentStream.push({ choices: [{ delta: { content: `Before tool ${i}.` } }] }, 1);
    currentStream.push({ object: "kotoyose.event", kind: "tool_call", id: `tc-${i}`, name: "Bash", tool_kind: "execute", input: { command: `echo ${i}` } }, 2);
    currentStream.push({ object: "kotoyose.event", kind: "tool_result", id: `tc-${i}`, ok: true, output: { text: `${i}`, exit_code: 0 } }, 3);
    currentStream.push({ object: "kotoyose.event", kind: "text_block_start" }, 4);
    currentStream.push({ choices: [{ delta: { content: `After tool ${i}.` } }] }, 5);
    currentStream.push("[DONE]", 6);
    currentStream.close();
    await flush();
  }

  // A1: Exactly 3 user bubbles and 3 assistant bubbles, none stuck in "Thinking…"
  const userMsgs = main.all("article").filter((a) => a.className.includes("chat-msg--user"));
  const assistantMsgs = main.all("article").filter((a) => a.className.includes("chat-msg--assistant"));
  assert.equal(userMsgs.length, 3, "Three sends must produce exactly 3 user bubbles");
  assert.equal(assistantMsgs.length, 3, "Three sends must produce exactly 3 assistant bubbles");
  assert.ok(
    assistantMsgs.every((a) => !a.textContent.includes("Thinking…")),
    "No assistant bubble may remain stuck in Thinking…",
  );

  // F1: Live text separated by explicit text_block_start renders two paragraphs
  assert.equal(assistantMsgs[0].all("p").length, 2, "Text after text_block_start must start a new paragraph");
  cleanup();
});

test("historical_events_fetched_once_shows_dash_steps_until_loaded_and_surfaces_fetch_error", async () => {
  resetMocks();
  const calls = [];
  api.sessionDetail = async () => ({
    title: "Error session",
    turns: [
      { id: 201, prompt: "One", response: "Ok", model: "local-claude", tokens_in: 10, tokens_out: 20 },
      { id: 202, prompt: "Two", response: "Ok", model: "local-claude", tokens_in: 10, tokens_out: 20 },
    ],
  });
  api.interactionEvents = async (id) => {
    calls.push(id);
    if (id === 202) throw new Error("Events endpoint failed");
    return {
      items: [
        { seq: 0, kind: "tool_call", payload: { type: "tool_call", id: "e1", name: "Read", input: { file_path: "a.js" } } },
        { seq: 1, kind: "tool_result", payload: { type: "tool_result", id: "e1", ok: true, output: { text: "ok" } } },
        { seq: 2, kind: "usage", payload: { type: "usage", prompt_tokens: 10, completion_tokens: 20, cache_read_tokens: 488000, cache_write_tokens: 23600, context_tokens: 102751 } },
      ],
    };
  };

  const cleanup = await renderChat(main, { config, rest: ["chat:err-ev"] });
  await flush();

  // B1: Each turn fetched at most once (even after opening Activity on turn 201)
  const toggleBtn = main.all("button").find((b) => b.className.includes("chat-events-toggle"));
  if (toggleBtn) {
    await toggleBtn.fire("click");
    await flush();
  }
  assert.equal(calls.filter((id) => id === 201).length, 1, "Turn 201 events must be fetched only once");

  // B3: Failed fetch keeps steps as "— steps" (not "0 steps") and surfaces error
  const bar = findStatusBar(main);
  assert.ok(bar.textContent.includes("— steps"), `Expected '— steps' when events failed; got '${bar.textContent}'`);
  assert.ok(bar.textContent.includes("488k cached"), `Expected cached token summary; got '${bar.textContent}'`);
  const errorEl = main.all("p").find((p) => p.className.includes("error"));
  assert.ok(errorEl && errorEl.textContent.includes("Events endpoint failed"), "Event fetch error must be surfaced");

  // C7 / E2: Historical turn with absent context_breakdown shows "not available" wording and "—" for remainder
  await findTabs(main)[2].fire("click");
  await flush();
  const ctxPanel = findPanels(main)[2];
  assert.match(ctxPanel.textContent, /not available/i);
  assert.ok(!ctxPanel.textContent.includes("appears once a turn starts"));
  const remainderRow = ctxPanel.all("div").find((d) => d.className.includes("chat-context-row--remainder"));
  assert.ok(remainderRow?.textContent.includes("—"), "Remainder must be '—' when breakdown is absent");
  cleanup();
});

test("trajectory_incremental_update_preserves_row_nodes_focus_and_scroll_during_text_streaming", async () => {
  resetMocks();
  const stream = createControlledStream("t-inc-1");
  api.chatStream = async () => stream.response;

  const cleanup = await renderChat(main, { config, rest: [] });
  await flush();

  const ta = main.all("textarea")[0];
  ta.value = "Stream test";
  await ta.fire("input");
  await main.all("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();

  await findTabs(main)[1].fire("click");
  await flush();

  stream.push({ object: "kotoyose.event", kind: "tool_call", id: "inc-1", name: "Bash", tool_kind: "execute", input: { command: "ls" } }, 0);
  await flush();

  const trajPanel = findPanels(main)[1];
  const listPane = trajPanel.all("div").find((d) => d.className.includes("chat-traj-list"));
  const firstRowBtn = trajPanel.all("button").find((b) => b.className.includes("chat-traj-row"));
  assert.ok(firstRowBtn);
  firstRowBtn.focus();
  listPane.scrollTop = 120;

  // Stream many text deltas — Trajectory row node, focus, and scrollTop must stay untouched
  for (let i = 1; i <= 10; i += 1) {
    stream.push({ choices: [{ delta: { content: `word${i} ` } }] }, i);
  }
  await flush();

  const afterRowBtn = trajPanel.all("button").find((b) => b.className.includes("chat-traj-row"));
  assert.equal(afterRowBtn, firstRowBtn, "Trajectory row DOM node must be preserved incrementally");
  assert.equal(document.activeElement, firstRowBtn, "Focus on Trajectory row must survive streaming");
  assert.equal(listPane.scrollTop, 120, "Trajectory scrollTop must not reset during streaming");

  // Completing tool_result patches existing row in place
  stream.push({ object: "kotoyose.event", kind: "tool_result", id: "inc-1", ok: true, output: { text: "ok", exit_code: 0 } }, 11);
  stream.push("[DONE]", 12);
  stream.close();
  await flush();
  assert.equal(trajPanel.all("button").find((b) => b.className.includes("chat-traj-row")), firstRowBtn);
  cleanup();
});

test("stopped_turn_after_reload_shows_calm_stopped_and_no_failed_sidebar_badge", async () => {
  resetMocks();
  api.sessions = async () => ({
    items: [{ conversation_key: "chat:stopped-1", title: "Stopped chat", model: "local-claude", live_status: "cancelled" }],
    total: 1,
  });
  api.chatTurns = async () => ({
    turns: [{
      turn_id: "t-stop-reload",
      conversation_key: "chat:stopped-1",
      interaction_id: 301,
      model: "local-claude",
      status: "failed",
      error_code: "cancelled",
      last_seq: 1,
      pending_approvals: [],
    }],
  });
  api.sessionDetail = async () => ({
    title: "Stopped chat",
    turns: [{ id: 301, prompt: "Write a story", response: "", model: "local-claude", status: "failed", error_message: "turn cancelled" }],
  });

  const cleanup = await renderChat(main, { config, rest: ["chat:stopped-1"] });
  await flush();

  const sidebarLink = main.all("a").find((a) => a.className.includes("chat-session-item"));
  assert.ok(sidebarLink);
  assert.ok(!sidebarLink.textContent.includes("Failed"), "Stopped turn must not show Failed badge in sidebar");
  const assistant = main.all("article").find((a) => a.className.includes("chat-msg--assistant"));
  assert.ok(assistant.textContent.includes("Stopped"), "Stopped turn history must show calm Stopped");
  assert.equal(assistant.all("p").filter((p) => p.className.includes("error")).length, 0);
  cleanup();
});

test("combo run target labels the turn without adding activity", async () => {
  resetMocks();
  const stream = createControlledStream("t-pool-live");
  let request;
  api.chatStream = async (body) => { request = body; return stream.response; };

  const loadCatalog = api.componentsCatalog;
  api.componentsCatalog = async () => ({
    ...await loadCatalog(),
    combos: [{ name: "my-pool" }],
    places: [{ name: "local" }],
    models: [{ model_ref: "claude/opus", provider: "claude", label: "Opus 5.5", places: { local: { connection: "cli" } } }],
  });
  const cleanup = await renderChat(main, { config, rest: [] });
  await flush();

  const engine = main.all("button").find((b) => b.getAttribute("data-selection") === "model");
  await engine.fire("click");
  await main.all("button").find((b) => b.textContent === "my-pool").fire("click");
  const ta = main.all("textarea")[0];
  ta.value = "Use pool";
  await ta.fire("input");
  await main.all("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();

  assert.equal(request.selection.model, "my-pool");
  assert.equal(Object.hasOwn(request.selection, "effort"), false);
  stream.push({ object: "kotoyose.event", kind: "run_target", model_ref: "claude/opus", connection: "cli", combo: "my-pool" }, 0);
  await flush();
  assert.equal(main.all("article").filter((node) => node.className.includes("chat-msg--assistant")).length, 1);
  assert.equal(main.all("div").find((node) => node.className.includes("chat-run-target")).textContent, "my-pool → Opus 5.5");
  // Frame 1: turn_started with requested = pool name, no context_breakdown
  stream.push({ object: "kotoyose.event", kind: "turn_started", turn_id: "t-pool-live", requested: "my-pool" }, 1);
  // Frame 1: role chunk with requested name
  stream.push({ model: "my-pool", choices: [{ delta: { role: "assistant" } }] }, 2);
  // Frame 2: content chunk with resolved alias
  stream.push({ model: "local-claude", choices: [{ delta: { content: "Pool reply." } }] }, 3);
  await flush();

  // E2: Context tab for pool turn shows "not available" wording, NOT "appears once a turn starts"
  await findTabs(main)[2].fire("click");
  await flush();
  const ctxPanel = findPanels(main)[2];
  assert.match(ctxPanel.textContent, /not available/i);
  assert.ok(!ctxPanel.textContent.includes("appears once a turn starts"));

  // Complete turn and verify pool -> alias meta row + Trajectory model
  stream.push("[DONE]", 4);
  stream.close();
  await flush();

  await findTabs(main)[0].fire("click");
  await flush();
  const metaEl = main.all("div").find((d) => d.className.includes("chat-run-target"));
  assert.ok(metaEl?.textContent.includes("my-pool → Opus 5.5"), `Expected 'my-pool → local-claude' in '${metaEl?.textContent}'`);

  await findTabs(main)[1].fire("click");
  await flush();
  const trajPanel = findPanels(main)[1];
  assert.ok(trajPanel.textContent.includes("local-claude"), "Trajectory header must reflect resolved pool alias");
  cleanup();
});

test("F4_sidebar_keeps_provisional_entry_until_reloaded_list_arrives", async () => {
  resetMocks();
  let sessionsCalls = 0;
  let resolveReload = null;
  let capturedConversationKey = null;

  api.sessions = async () => {
    sessionsCalls += 1;
    if (sessionsCalls === 1) return { items: [], total: 0 };
    return new Promise((resolve) => {
      resolveReload = () => resolve({
        items: [{
          conversation_key: capturedConversationKey,
          title: "Only conversation",
          model: "local-claude",
          last_seen_at: "2026-12-02T12:00:00Z",
        }],
        total: 1,
      });
    });
  };

  const stream = createControlledStream("t-only-1");
  api.chatStream = async (_body, opts) => {
    capturedConversationKey = opts?.conversationKey || null;
    return stream.response;
  };

  const cleanup = await renderChat(main, { config, rest: [] });
  await flush();

  const sidebarList = main.all("div").find((d) => d.className.includes("chat-sidebar-list"));
  assert.ok(sidebarList.textContent.includes("No conversations yet."));

  const ta = main.all("textarea")[0];
  ta.value = "Only conversation";
  await ta.fire("input");
  await main.all("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();

  assert.equal(sidebarList.all("a").length, 1);
  assert.ok(!sidebarList.textContent.includes("No conversations yet."));

  // Complete the turn BEFORE the reloaded api.sessions() resolves
  stream.push({ choices: [{ delta: { content: "Hi" } }] }, 0);
  stream.push("[DONE]", 1);
  stream.close();
  await flush();

  // F4: Provisional entry must remain rendered while reload is in flight (no flash of "No conversations yet.")
  assert.equal(sidebarList.all("a").length, 1, "Provisional entry must stay visible until reloaded list arrives");
  assert.ok(!sidebarList.textContent.includes("No conversations yet."), "Sidebar must not flash empty state on turn end");

  // Once reloaded list arrives, it replaces the provisional entry cleanly with no duplicates
  resolveReload();
  await flush();
  assert.equal(sidebarList.all("a").length, 1);
  assert.ok(sidebarList.textContent.includes("Only conversation"));
  cleanup();
});

test("F5_trajectory_omits_fake_sub_threshold_and_single_event_durations_and_marks_open_stopped", async () => {
  resetMocks();
  api.sessionDetail = async () => ({
    title: "Trajectory durations",
    turns: [{
      id: 501,
      prompt: "Run codex cmds",
      response: "Done",
      model: "codex-auth-test",
      received_at: "2026-12-02T10:00:00.000Z",
      duration_ms: 5000,
      status: "failed",
      error_message: "turn cancelled",
    }],
  });
  api.interactionEvents = async () => ({
    items: [
      // 1 ms burst gap (Codex arrival artifact) -> must omit duration
      { seq: 0, kind: "tool_call", ts: "2026-12-02T10:00:01.000Z", payload: { type: "tool_call", id: "burst-1", name: "commandExecution", kind: "execute", title: "ls /tmp" } },
      { seq: 1, kind: "tool_result", ts: "2026-12-02T10:00:01.001Z", payload: { type: "tool_result", id: "burst-1", ok: false } },
      // Arrival gap (150 ms) without driver timing -> must omit duration
      { seq: 2, kind: "tool_call", ts: "2026-12-02T10:00:02.000Z", payload: { type: "tool_call", id: "real-1", name: "Bash", kind: "execute", title: "wc -l a.txt" } },
      { seq: 3, kind: "tool_result", ts: "2026-12-02T10:00:02.150Z", payload: { type: "tool_result", id: "real-1", ok: true } },
      // Single event without matching call -> must omit duration
      { seq: 4, kind: "tool_result", ts: "2026-12-02T10:00:03.000Z", payload: { type: "tool_result", id: "solo-1", ok: true, title: "Solo result" } },
      // Open tool call on stopped turn -> must render as stopped (F2) with no duration
      { seq: 5, kind: "tool_call", ts: "2026-12-02T10:00:04.000Z", payload: { type: "tool_call", id: "open-1", name: "Bash", kind: "execute", status: "in_progress", title: "sleep 20" } },
      // Explicit driver duration_ms (even < 10 ms) -> trusted and shown
      { seq: 6, kind: "tool_call", ts: "2026-12-02T10:00:05.000Z", payload: { type: "tool_call", id: "exp-1", name: "Bash", kind: "execute", title: "true" } },
      { seq: 7, kind: "tool_result", ts: "2026-12-02T10:00:05.001Z", payload: { type: "tool_result", id: "exp-1", ok: true, duration_ms: 42 } },
      // Replayed live events without server ts -> client receivedAt must be ignored (no fake duration)
      { seq: 8, kind: "tool_call", receivedAt: 1000, replayed: true, payload: { type: "tool_call", id: "rep-1", name: "Bash", kind: "execute", title: "echo rep" } },
      { seq: 9, kind: "tool_result", receivedAt: 1050, replayed: true, payload: { type: "tool_result", id: "rep-1", ok: true } },
    ],
  });

  const cleanup = await renderChat(main, { config, rest: ["chat:traj-f5"] });
  await flush();

  await findTabs(main)[1].fire("click");
  await flush();

  const trajPanel = findPanels(main)[1];
  const rows = trajPanel.all("button").filter((b) => b.className.includes("chat-traj-row"));
  assert.equal(rows.length, 6);

  // Row 0: 1ms burst -> must NOT show "1ms"
  assert.ok(!rows[0].textContent.includes("1ms"), `Burst duration must be omitted; got '${rows[0].textContent}'`);
  // Row 1: 150ms arrival gap -> must omit "150ms" (not driver execution time)
  assert.ok(!rows[1].textContent.includes("150ms"), `Arrival-gap duration must be omitted; got '${rows[1].textContent}'`);
  // Row 2: single event -> must NOT show "0ms"
  assert.ok(!rows[2].textContent.includes("0ms"), `Single-event duration must be omitted; got '${rows[2].textContent}'`);
  // Row 3: open tool on stopped turn -> must show "stopped", not "running"
  assert.ok(rows[3].textContent.includes("stopped"), `Open tool on stopped turn must show stopped; got '${rows[3].textContent}'`);
  assert.ok(!rows[3].textContent.includes("running"));
  // Row 4: explicit payload.duration_ms -> shown
  assert.ok(rows[4].textContent.includes("42ms"), `Explicit duration_ms must be shown; got '${rows[4].textContent}'`);
  // Row 5: replayed client timestamps -> omitted
  assert.ok(!rows[5].textContent.includes("50ms"), `Replayed client receivedAt duration must be omitted; got '${rows[5].textContent}'`);
  cleanup();
});

test("F5_trajectory_renders_explicit_driver_duration_ms_and_omits_gap_derived_durations", async () => {
  resetMocks();
  api.sessionDetail = async () => ({
    title: "Explicit driver durations",
    turns: [{
      id: 502,
      prompt: "Check explicit durations",
      response: "Done",
      model: "local-claude",
      received_at: "2026-12-02T10:00:00.000Z",
      duration_ms: 6000,
    }],
  });
  api.interactionEvents = async () => ({
    items: [
      // Gap-derived 61 ms and 4.2 s arrival timestamps without driver timing -> must omit duration
      { seq: 0, kind: "tool_call", ts: "2026-12-02T10:00:01.000Z", payload: { type: "tool_call", id: "gap-61", name: "Read", kind: "read", title: "read a.rs" } },
      { seq: 1, kind: "tool_result", ts: "2026-12-02T10:00:01.061Z", payload: { type: "tool_result", id: "gap-61", ok: true } },
      { seq: 2, kind: "tool_call", ts: "2026-12-02T10:00:02.000Z", payload: { type: "tool_call", id: "gap-4200", name: "Bash", kind: "execute", title: "cargo check" } },
      { seq: 3, kind: "tool_result", ts: "2026-12-02T10:00:06.200Z", payload: { type: "tool_result", id: "gap-4200", ok: true } },
      // Explicit duration_ms < 10 ms -> rendered (not filtered by any min threshold)
      { seq: 4, kind: "tool_call", ts: "2026-12-02T10:00:07.000Z", payload: { type: "tool_call", id: "exp-fast", name: "Bash", kind: "execute", title: "true" } },
      { seq: 5, kind: "tool_result", ts: "2026-12-02T10:00:07.001Z", payload: { type: "tool_result", id: "exp-fast", ok: true, duration_ms: 6 } },
      // Explicit duration_ms multi-second -> rendered
      { seq: 6, kind: "tool_call", ts: "2026-12-02T10:00:08.000Z", payload: { type: "tool_call", id: "exp-sec", name: "Bash", kind: "execute", title: "sleep 1.5" } },
      { seq: 7, kind: "tool_result", ts: "2026-12-02T10:00:08.005Z", payload: { type: "tool_result", id: "exp-sec", ok: true, duration_ms: 1500 } },
      // Explicit driver started_at + ended_at -> rendered
      { seq: 8, kind: "tool_call", ts: "2026-12-02T10:00:10.000Z", payload: { type: "tool_call", id: "exp-span", name: "Read", kind: "read", title: "read b.rs", started_at: "2026-12-02T10:00:10.000Z" } },
      { seq: 9, kind: "tool_result", ts: "2026-12-02T10:00:10.010Z", payload: { type: "tool_result", id: "exp-span", ok: true, ended_at: "2026-12-02T10:00:10.250Z" } },
    ],
  });

  const cleanup = await renderChat(main, { config, rest: ["chat:traj-explicit"] });
  await flush();
  await findTabs(main)[1].fire("click");
  await flush();

  const trajPanel = findPanels(main)[1];
  const rows = trajPanel.all("button").filter((b) => b.className.includes("chat-traj-row"));
  assert.equal(rows.length, 5);
  assert.ok(!rows[0].textContent.includes("61ms"), `61ms gap-derived duration must be omitted; got '${rows[0].textContent}'`);
  assert.ok(!rows[1].textContent.includes("4.2s"), `4.2s gap-derived duration must be omitted; got '${rows[1].textContent}'`);
  assert.ok(rows[2].textContent.includes("6ms"), `Explicit 6ms duration_ms must render; got '${rows[2].textContent}'`);
  assert.ok(rows[3].textContent.includes("1.5s"), `Explicit 1500ms duration_ms must render; got '${rows[3].textContent}'`);
  assert.ok(rows[4].textContent.includes("250ms"), `Explicit started_at+ended_at must render 250ms; got '${rows[4].textContent}'`);
  cleanup();
});

test("F4_sidebar_reload_race_preserves_provisional_unless_in_list_or_ended_before_reload", async () => {
  resetMocks();
  let resolveReload2 = null;
  let reloadCalls = 0;

  api.sessions = async () => {
    reloadCalls += 1;
    if (reloadCalls === 1) return { items: [], total: 0 };
    if (reloadCalls === 2) {
      return new Promise((resolve) => { resolveReload2 = resolve; });
    }
    return { items: [{ conversation_key: "chat:first-conv", title: "First conv", model: "local-claude" }], total: 1 };
  };

  let streamSeq = 0;
  const streams = [];
  api.chatStream = async () => {
    const s = createControlledStream(`t-race-${++streamSeq}`);
    streams.push(s);
    return s.response;
  };

  const cleanup = await renderChat(main, { config, rest: [] });
  await flush();
  assert.equal(reloadCalls, 1);

  // Finish an initial turn so stream.js triggers reload2 (sessionsCalls === 2, stays pending)
  const ta = main.all("textarea")[0];
  ta.value = "First conv";
  await ta.fire("input");
  await main.all("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();
  streams[0].push({ choices: [{ delta: { content: "Ok" } }] }, 0);
  streams[0].push("[DONE]", 1);
  streams[0].close();
  await flush();
  assert.equal(reloadCalls, 2);

  // Start and complete a background provisional turn while reload2 is still in flight
  turnStore.start({
    conversationKey: "chat:race-bg",
    body: { model: "local-claude", stream: true, messages: [{ role: "user", content: "Bg race" }] },
    prompt: "Bg race",
    title: "Bg race",
  });
  await flush();
  streams[1].push({ choices: [{ delta: { content: "Done" } }] }, 0);
  streams[1].push("[DONE]", 1);
  streams[1].close();
  await flush();

  const sidebarList = main.all("div").find((d) => d.className.includes("chat-sidebar-list"));
  assert.ok(sidebarList.textContent.includes("Bg race"));

  // reload2 resolves WITHOUT chat:race-bg -> must NOT clear chat:race-bg because it ended AFTER reload2 started
  resolveReload2({ items: [{ conversation_key: "chat:first-conv", title: "First conv", model: "local-claude" }], total: 1 });
  await flush();
  assert.ok(sidebarList.textContent.includes("Bg race"), "Provisional entry that ended after reload started must survive stale reload");
  cleanup();

  // reload3 starts AFTER chat:race-bg already ended and omits it -> now it clears
  const cleanup2 = await renderChat(main, { config, rest: [] });
  await flush();
  assert.equal(reloadCalls, 3);
  const sidebarList2 = main.all("div").find((d) => d.className.includes("chat-sidebar-list"));
  assert.ok(!sidebarList2.textContent.includes("Bg race"), "Provisional entry that ended before reload started must clear when omitted from newer reload");
  cleanup2();
});

test("a stored run target hydrates the historical turn without creating an activity row", async () => {
  const { renderHistoricalTurn } = await load("pages/chat/timeline.js");
  const [assistant] = renderHistoricalTurn({ id: 42, response: "Answer", model: "adhoc:fallback/-/local" }, {
    catalog: { models: [{ model_ref: "claude/opus", label: "Opus 5.5" }] },
    loadEvents: async () => [],
  });
  assert.doesNotMatch(assistant.textContent, /adhoc:/);
  assert.equal(assistant.hydrateEvents([
    { kind: "run_target", payload: { type: "run_target", model_ref: "claude/opus", combo: "fallback" } },
  ]), true);
  assert.equal(assistant.all("div").find((d) => d.className.includes("chat-run-target")).textContent, "fallback → Opus 5.5");
  assert.equal(assistant.all("button").find((b) => b.className.includes("chat-events-toggle")).textContent, "No activity");
});
