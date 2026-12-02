import assert from "node:assert/strict";
import { test } from "node:test";
import {
  TURN_STATUS,
  isInProgressInteraction,
  isTurnOwnedByLiveRecord,
  partitionHistoryTurns,
} from "./turn-status.js";

test("isInProgressInteraction matches only in-progress / active interaction statuses", () => {
  assert.equal(isInProgressInteraction({ status: "in_progress" }), true);
  assert.equal(isInProgressInteraction({ status: "IN_PROGRESS" }), true);
  assert.equal(isInProgressInteraction({ status: TURN_STATUS.RUNNING }), true);
  assert.equal(isInProgressInteraction({ status: TURN_STATUS.AWAITING_APPROVAL }), true);

  assert.equal(isInProgressInteraction({ status: "completed" }), false);
  assert.equal(isInProgressInteraction({ status: "failed" }), false);
  assert.equal(isInProgressInteraction({ status: "stopped" }), false);
  assert.equal(isInProgressInteraction({ id: 1 }), false);
  assert.equal(isInProgressInteraction(null), false);
});

test("isTurnOwnedByLiveRecord identifies interactions owned by turnStore live view", () => {
  const liveWithId = { interactionId: 43, status: TURN_STATUS.RUNNING };
  const awaitingWithId = { interactionId: 43, status: TURN_STATUS.AWAITING_APPROVAL };
  const liveNoId = { interactionId: null, status: TURN_STATUS.RUNNING };
  const completedRecord = { interactionId: 43, status: TURN_STATUS.COMPLETED };

  // Live record owns matching interactionId regardless of status field
  assert.equal(isTurnOwnedByLiveRecord({ id: 43, status: "in_progress" }, liveWithId), true);
  assert.equal(isTurnOwnedByLiveRecord({ id: 43 }, liveWithId), true);
  assert.equal(isTurnOwnedByLiveRecord({ id: 43, status: "in_progress" }, awaitingWithId), true);
  assert.equal(isTurnOwnedByLiveRecord({ id: 42, status: "completed" }, liveWithId), false);

  // Live record without interactionId yet owns an in_progress DB snapshot, not completed turns
  assert.equal(isTurnOwnedByLiveRecord({ id: 43, status: "in_progress" }, liveNoId), true);
  assert.equal(isTurnOwnedByLiveRecord({ id: 42, status: "completed" }, liveNoId), false);

  // Completed record owns stale in_progress DB snapshot of same id, NOT completed DB row
  assert.equal(isTurnOwnedByLiveRecord({ id: 43, status: "in_progress" }, completedRecord), true);
  assert.equal(isTurnOwnedByLiveRecord({ id: 43, status: "completed" }, completedRecord), false);
  assert.equal(isTurnOwnedByLiveRecord({ id: 43 }, completedRecord), false);

  // Finalized in-memory turn referencing the same record is never treated as a stale history duplicate
  assert.equal(isTurnOwnedByLiveRecord({ id: 43, status: "in_progress", _turnRecord: liveWithId }, liveWithId), false);
  assert.equal(isTurnOwnedByLiveRecord({ id: 43, status: "in_progress" }, null), false);
});

test("partitionHistoryTurns separates live-owned interactions from historical turns", () => {
  const liveRecord = { interactionId: 44, status: TURN_STATUS.RUNNING };
  const turns = [
    { id: 42, prompt: "p1", response: "r1", status: "completed" },
    { id: 44, prompt: "p2", response: null, status: "in_progress" },
  ];

  const { historicalTurns, ownedTurns } = partitionHistoryTurns(turns, liveRecord);
  assert.deepEqual(historicalTurns.map((t) => t.id), [42]);
  assert.deepEqual(ownedTurns.map((t) => t.id), [44]);

  const noLive = partitionHistoryTurns(turns, null);
  assert.deepEqual(noLive.historicalTurns.map((t) => t.id), [42, 44]);
  assert.deepEqual(noLive.ownedTurns, []);
});
