import assert from "node:assert/strict";
import { test } from "node:test";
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
  return root.querySelectorAll("button").filter((b) => b.getAttribute("role") === "tab");
}

function findPanels(root) {
  return root.querySelectorAll("div").filter((d) => d.getAttribute("role") === "tabpanel");
}

function findStatusBar(root) {
  return root.querySelectorAll("div").find((d) => d.className.includes("chat-status-bar"));
}

test("tabs_switch_views", async () => {
  resetMocks();
  api.sessionDetail = async () => ({
    title: "Tabs session",
    turns: [{ id: 10, prompt: "Hello", response: "Hi there", model: "local-claude", tokens_in: 12, tokens_out: 8 }],
  });

  const cleanup1 = await renderChat(main, { config, rest: ["chat:tabs-1"] });
  await flush();

  const tablist = main.querySelectorAll("div").find((d) => d.getAttribute("role") === "tablist");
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
  const primary = contextPanel.querySelectorAll("div").find((d) => d.className.includes("chat-context-numbers"));
  assert.equal(primary?.textContent, "—", "Context numbers must show '—' when window is unknown");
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

  const rows = trajPanel.querySelectorAll("button").filter((b) => b.className.includes("chat-traj-row"));
  assert.equal(rows.length, 2, "Trajectory must render one row per event");

  // Select the tool_result row and verify inspector opens with Task 10 diff renderer
  await rows[1].fire("click");
  await flush();
  assert.equal(rows[1].getAttribute("aria-pressed"), "true");

  const inspector = trajPanel.querySelectorAll("aside")[0];
  assert.ok(inspector && !inspector.hidden, "Selecting a row must open the inspector");
  assert.ok(inspector.querySelectorAll("div").some((d) => d.className.includes("diff-line--remove") && d.textContent.includes("old_fn()")));
  assert.ok(inspector.querySelectorAll("div").some((d) => d.className.includes("diff-line--add") && d.textContent.includes("new_fn()")));
  assert.ok(inspector.textContent.includes("src/main.rs"));
  assert.ok(inspector.textContent.includes("120 → 60"), "Inspector must show usage");

  // Closing the inspector hides it and clears aria-pressed
  const closeBtn = inspector.querySelectorAll("button").find((b) => b.getAttribute("aria-label") === "Close inspector");
  assert.ok(closeBtn);
  await closeBtn.fire("click");
  await flush();
  assert.equal(inspector.hidden, true);
  assert.equal(rows[1].getAttribute("aria-pressed"), "false");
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

  const ta = main.querySelectorAll("textarea")[0];
  ta.value = "Check directory";
  await ta.fire("input");
  await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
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
  const rows = trajPanel.querySelectorAll("button").filter((b) => b.className.includes("chat-traj-row"));
  const thinkRows = rows.filter((r) => r.textContent.includes("thinking"));
  assert.equal(thinkRows.length, 1, "Adjacent thinking_delta frames must coalesce into one thinking row");
  const execRow = rows.find((r) => r.textContent.includes("Run ls"));
  assert.ok(execRow);
  await execRow.fire("click");
  await flush();
  const inspector = trajPanel.querySelectorAll("aside")[0];
  assert.ok(inspector.textContent.includes("$ ls -la"), "Inspector must reuse Task 10 execute renderer");
  cleanup();
});
