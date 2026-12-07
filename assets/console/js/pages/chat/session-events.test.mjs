import assert from "node:assert/strict";
import { test } from "node:test";
import {
  EVENT_FETCH_CONCURRENCY,
  TURN_EVENTS_STATE,
  createSessionEventsStore,
  mergeProvisionalSessions,
  sidebarLiveStatuses,
} from "./session-events.js";
import { TURN_STATUS } from "./turn-status.js";

test("createSessionEventsStore caches fetches, deduplicates inflight, and respects EVENT_FETCH_CONCURRENCY", async () => {
  assert.ok(EVENT_FETCH_CONCURRENCY >= 1 && EVENT_FETCH_CONCURRENCY <= 6);
  let inflight = 0;
  let maxInflight = 0;
  const calls = [];
  const resolvers = new Map();

  const store = createSessionEventsStore({
    fetchEvents: (id) => {
      calls.push(id);
      inflight += 1;
      if (inflight > maxInflight) maxInflight = inflight;
      return new Promise((resolve) => {
        resolvers.set(id, (items) => {
          inflight -= 1;
          resolve({ items });
        });
      });
    },
    getLiveTurn: () => null,
  });

  const turns = [1, 2, 3, 4, 5].map((id) => ({ id, prompt: `p${id}`, response: `r${id}`, model: "m" }));
  store.setTurns(turns);

  // Before loading finishes, stepsKnown must be false and stepCount must be null (never 0)
  const initialMetrics = store.getMetrics("chat:c1");
  assert.equal(initialMetrics.stepsKnown, false);
  assert.equal(initialMetrics.stepCount, null);

  const loadAll = store.ensureAllEvents();
  // Calling loadTurnEvents for turn 1 while already inflight must deduplicate (no second fetch)
  const dupLoad = store.loadTurnEvents(1);
  assert.equal(maxInflight, EVENT_FETCH_CONCURRENCY, "Must cap concurrent fetches to EVENT_FETCH_CONCURRENCY");

  // Resolve in waves
  for (const id of [1, 2, 3]) {
    resolvers.get(id)([
      { seq: 0, kind: "tool_call", payload: { type: "tool_call", id: `tc-${id}`, name: "Read" } },
    ]);
  }
  await new Promise((r) => setImmediate(r));
  for (const id of [4, 5]) {
    resolvers.get(id)([]);
  }
  await Promise.all([loadAll, dupLoad]);

  assert.equal(calls.length, 5, "Each turn ID must be fetched exactly once");
  assert.equal(maxInflight, EVENT_FETCH_CONCURRENCY);

  // Subsequent loadTurnEvents / ensureAllEvents must hit cache (0 extra fetches)
  await store.loadTurnEvents(1);
  await store.ensureAllEvents();
  assert.equal(calls.length, 5, "Cached events must not be refetched");

  const finalMetrics = store.getMetrics("chat:c1");
  assert.equal(finalMetrics.stepsKnown, true);
  assert.equal(finalMetrics.stepCount, 3);
  assert.equal(store.getTurnEventsState(1).status, TURN_EVENTS_STATE.LOADED);
  assert.equal(store.getLoadError(), null);
});

test("createSessionEventsStore surfaces fetch failure and keeps stepCount null", async () => {
  const store = createSessionEventsStore({
    fetchEvents: async (id) => {
      if (id === 2) throw new Error("Network timeout");
      return { items: [{ seq: 0, kind: "tool_call", payload: { type: "tool_call", id: "tc-1", name: "Bash" } }] };
    },
    getLiveTurn: () => null,
  });

  store.setTurns([
    { id: 1, prompt: "a", response: "b", model: "m" },
    { id: 2, prompt: "c", response: "d", model: "m" },
  ]);
  await store.ensureAllEvents();

  assert.equal(store.getTurnEventsState(1).status, TURN_EVENTS_STATE.LOADED);
  assert.equal(store.getTurnEventsState(2).status, TURN_EVENTS_STATE.FAILED);
  assert.match(store.getLoadError() || "", /Network timeout/);

  const metrics = store.getMetrics("chat:fail");
  assert.equal(metrics.stepsKnown, false, "Failed turn events must keep stepsKnown false");
  assert.equal(metrics.stepCount, null, "Must never synthesize 0 steps when an event fetch failed");
});

test("createSessionEventsStore enriches matching historical turn with live record metadata and memoizes unchanged summaries", async () => {
  const liveRecord = {
    conversationKey: "chat:enrich",
    interactionId: 10,
    model: "claude",
    status: TURN_STATUS.COMPLETED,
    startedAt: 1000,
    firstTokenAt: 2000,
    metrics: { ttft_ms: 1000, tokens_per_second: 50 },
    finishedAt: 4000,
    contextBreakdown: { system_prompt_tokens: 100, skills_tokens: 20, sandbox_tokens: 0, mcp_servers: ["fs"] },
    usage: { prompt_tokens: 50, completion_tokens: 100, context_tokens: 500, context_window: 2000 },
    events: [],
    eventLog: [],
    insightsVersion: 1,
  };
  const store = createSessionEventsStore({
    fetchEvents: async () => ({ items: [] }),
    getLiveTurn: (key) => (key === "chat:enrich" ? liveRecord : null),
  });
  store.setTurns([
    { id: 9, prompt: "old", response: "old", model: "claude", tokens_in: 10, tokens_out: 10 },
    { id: 10, prompt: "new", response: "new", model: "claude", tokens_in: 50, tokens_out: 100 },
  ]);
  await store.ensureAllEvents();

  const metrics1 = store.getMetrics("chat:enrich");
  assert.equal(metrics1.turnCount, 2, "Matching interactionId must not duplicate turn");
  assert.equal(metrics1.breakdown.available, true, "Live contextBreakdown must survive into assembled session turns");
  assert.equal(metrics1.tokensPerSecond, 50, "Live server metrics must survive into assembled session turns");

  const metrics2 = store.getMetrics("chat:enrich");
  assert.equal(metrics2.turnSummaries[0], metrics1.turnSummaries[0], "Unchanged historical turn summary must be memoized");
});

test("createSessionEventsStore replaces stale in_progress turn with live record in getSessionTurns", () => {
  const liveRecord = {
    conversationKey: "chat:live-owned",
    interactionId: 43,
    model: "claude",
    status: TURN_STATUS.RUNNING,
    startedAt: 1000,
    firstTokenAt: null,
    finishedAt: null,
    usage: { prompt_tokens: 12, completion_tokens: 34 },
    events: [],
    eventLog: [{ kind: "tool_call", id: "tc-live", name: "Read" }],
    insightsVersion: 1,
  };
  const store = createSessionEventsStore({
    fetchEvents: async () => ({ items: [] }),
    getLiveTurn: (key) => (key === "chat:live-owned" ? liveRecord : null),
  });
  store.setTurns([
    { id: 42, prompt: "old", response: "ok", model: "claude", status: "completed" },
    { id: 43, prompt: "live", response: null, model: "claude", status: "in_progress" },
  ]);

  const assembled = store.getSessionTurns("chat:live-owned");
  assert.equal(assembled.length, 2, "Live interaction must not be duplicated");
  assert.equal(assembled[0].id, 42);
  assert.equal(assembled[1]._turnRecord, liveRecord, "Stale in_progress row must yield to live _turnRecord");
});

test("mergeProvisionalSessions prepends active new conversations and deduplicates once persisted", () => {
  const serverSessions = [
    { conversation_key: "chat:old", title: "Old chat", model: "claude", last_seen_at: "2026-12-02T10:00:00Z" },
  ];
  const liveRecords = [
    { conversation_key: "chat:new", title: "Brand new", model: "claude", last_seen_at: "2026-12-02T10:05:00Z", live_status: TURN_STATUS.RUNNING, is_active: true },
    { conversation_key: "chat:old", title: "Old chat", model: "claude", last_seen_at: "2026-12-02T10:01:00Z", live_status: TURN_STATUS.RUNNING, is_active: true },
  ];

  const merged = mergeProvisionalSessions(serverSessions, liveRecords, "");
  assert.deepEqual(merged.map((s) => s.conversation_key), ["chat:new", "chat:old"]);
  assert.equal(merged[0].provisional, true);

  // Respects search query filter
  const filtered = mergeProvisionalSessions(serverSessions, liveRecords, "Old");
  assert.deepEqual(filtered.map((s) => s.conversation_key), ["chat:old"]);
});

test("sidebar live status belongs to the newest row for each conversation", () => {
  const newest = { conversation_key: "chat", runtime_session_id: "new" };
  const older = { conversation_key: "chat", runtime_session_id: "old", is_active: true };
  const other = { conversation_key: "other", live_status: "awaiting_approval" };
  const rows = [newest, other, older];
  const statuses = sidebarLiveStatuses(rows, new Map([["chat", "running"]]), (key) => key === "chat");
  assert.equal(statuses.get(newest), "running");
  assert.equal(statuses.get(other), "awaiting_approval");
  assert.equal(statuses.get(older), undefined);
});
