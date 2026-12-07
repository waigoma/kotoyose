import assert from "node:assert/strict";
import { test } from "node:test";
import {
  agentRows,
  panelBadge,
  shouldAutoOpen,
  wakeAction,
  wakeNotice,
} from "./agents-model.js";

test("agentRows shows elapsed minutes and the current tool", () => {
  const now = Date.parse("2026-12-07T12:12:00Z");
  const rows = agentRows({
    agents: [
      {
        task_id: "t-1",
        conversation_id: "delegate-1",
        label: "researcher",
        status: "running",
        started_at: "2026-12-07T12:00:00Z",
        ended_at: null,
        tool: { title: "Bash", status: "running" },
        approvals: [],
        delivered: false,
        error: null,
      },
    ],
  }, now);

  assert.equal(rows.length, 1);
  assert.deepEqual(rows[0], {
    taskId: "t-1",
    conversationId: "delegate-1",
    label: "researcher",
    elapsed: "12m",
    state: "running",
    tool: "Bash — running",
    approvals: [],
    canStop: true,
    errorText: null,
  });
});

test("agentRows marks an agent waiting for approval", () => {
  const now = Date.parse("2026-12-07T12:03:00Z");
  const approval = { request_id: "req-1", title: "Run cargo test", tool_kind: "execute" };
  const rows = agentRows({
    agents: [
      {
        task_id: "t-2",
        conversation_id: "delegate-2",
        label: "writer",
        status: "running",
        started_at: "2026-12-07T12:00:00Z",
        ended_at: null,
        tool: { title: "Bash", status: "in_progress" },
        approvals: [approval],
        delivered: false,
        error: null,
      },
    ],
  }, now);

  assert.equal(rows.length, 1);
  assert.equal(rows[0].state, "approval");
  assert.equal(rows[0].canStop, true);
  assert.equal(rows[0].tool, "Bash — running");
  assert.deepEqual(rows[0].approvals, [approval]);
});

test("panelBadge turns attention when approvals are pending", () => {
  assert.deepEqual(panelBadge(null), { count: 0, tone: "neutral" });
  assert.deepEqual(panelBadge({ running: 2, approvals: 0 }), { count: 2, tone: "neutral" });
  assert.deepEqual(panelBadge({ running: 2, approvals: 1 }), { count: 2, tone: "attention" });
});

test("shouldAutoOpen only fires when approvals appear", () => {
  assert.equal(shouldAutoOpen(0, 1), true);
  assert.equal(shouldAutoOpen(0, 2), true);
  assert.equal(shouldAutoOpen(1, 1), false);
  assert.equal(shouldAutoOpen(1, 2), false);
  assert.equal(shouldAutoOpen(1, 0), false);
  assert.equal(shouldAutoOpen({ approvals: 0 }, { approvals: 1 }), true);
  assert.equal(shouldAutoOpen({ approvals: 1 }, { approvals: 1 }), false);
  assert.equal(shouldAutoOpen({ approvals: 1 }, { approvals: 0 }), false);
});

test("agentRows lists only undelivered agents for the panel", () => {
  const now = Date.parse("2026-12-07T12:10:00Z");
  const rows = agentRows({
    agents: [
      {
        task_id: "t-delivered",
        label: "done-old",
        status: "completed",
        started_at: "2026-12-07T12:00:00Z",
        ended_at: "2026-12-07T12:02:00Z",
        tool: null,
        approvals: [],
        delivered: true,
        error: null,
      },
      {
        task_id: "t-undelivered-done",
        label: "done-new",
        status: "completed",
        started_at: "2026-12-07T12:05:00Z",
        ended_at: "2026-12-07T12:08:00Z",
        tool: null,
        approvals: [],
        delivered: false,
        error: null,
      },
      {
        task_id: "t-failed",
        label: "broken",
        status: "failed",
        started_at: "2026-12-07T12:06:00Z",
        ended_at: "2026-12-07T12:07:00Z",
        tool: null,
        approvals: [],
        delivered: false,
        error: "Process exited with status 1",
      },
    ],
  }, now);

  assert.deepEqual(rows.map((r) => r.taskId), ["t-undelivered-done", "t-failed"]);
  assert.equal(rows[0].state, "completed");
  assert.equal(rows[0].elapsed, "3m");
  assert.equal(rows[0].canStop, false);
  assert.equal(rows[1].state, "failed");
  assert.equal(rows[1].errorText, "Process exited with status 1");
});

test("wakeAction picks sync for a live unknown wake and reload for a finished one", () => {
  const known = new Set();
  const live = new Set();

  // Wake turn is currently running and not yet in turnStore
  assert.equal(
    wakeAction({
      parent_turn_id: "t-wake-1",
      last_wake: { turn_id: "t-wake-1", started_at: "2026-12-07T12:00:00Z" },
    }, known, live),
    "sync",
  );

  // Already tracked as live in turnStore
  assert.equal(
    wakeAction({
      parent_turn_id: "t-wake-1",
      last_wake: { turn_id: "t-wake-1", started_at: "2026-12-07T12:00:00Z" },
    }, known, new Set(["t-wake-1"])),
    "noop",
  );

  // Wake turn finished between polls (parent_turn_id is null, not in known or live)
  assert.equal(
    wakeAction({
      parent_turn_id: null,
      last_wake: { turn_id: "t-wake-1", started_at: "2026-12-07T12:00:00Z" },
    }, known, live),
    "reload",
  );

  // Non-wake live parent turn not yet in turnStore
  assert.equal(
    wakeAction({
      parent_turn_id: "t-user-2",
      last_wake: null,
    }, known, live),
    "sync",
  );
});

test("wakeAction does not reload the same wake twice", () => {
  const known = new Set(["t-wake-1"]);
  const live = new Set();

  assert.equal(
    wakeAction({
      parent_turn_id: null,
      last_wake: { turn_id: "t-wake-1", started_at: "2026-12-07T12:00:00Z" },
    }, known, live),
    "noop",
  );
  assert.equal(wakeAction(null, known, live), "noop");
});

test("wakeNotice shows why the conversation was not woken", () => {
  assert.equal(wakeNotice(null), null);
  assert.equal(wakeNotice({ chain: { count: 2, limit: 30, stopped: false }, wake_error: null }), null);

  const stoppedMsg = wakeNotice({ chain: { count: 30, limit: 30, stopped: true }, wake_error: null });
  assert.ok(stoppedMsg && stoppedMsg.includes("30") && /reply/i.test(stoppedMsg), stoppedMsg);

  const errorMsg = wakeNotice({ chain: { count: 1, limit: 30, stopped: false }, wake_error: "Alias not found" });
  assert.ok(errorMsg && errorMsg.includes("Alias not found"), errorMsg);
});
