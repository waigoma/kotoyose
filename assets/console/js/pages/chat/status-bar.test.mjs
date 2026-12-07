import assert from "node:assert/strict";
import test from "node:test";
import { computeSessionMetrics } from "./chat-metrics.js";
import { buildStatusItems } from "./status-bar.js";

test("status bar joins available metrics and labels server estimates", () => {
  const speed = (metrics) => buildStatusItems(computeSessionMetrics([{ metrics }]))
    .find((item) => item.id === "speed");

  assert.equal(speed({ ttft_ms: 1000, tokens_per_second: 20 }).text, "TTFT 1.0s · 20.0 tok/s");
  assert.equal(speed({ ttft_ms: 1000 }).text, "TTFT 1.0s");
  const estimate = speed({ tokens_per_second: 20, estimated: true });
  assert.equal(estimate.text, "≈ 20 tok/s");
  assert.equal(estimate.title, "Estimated from characters (≈4 per token)");
  assert.equal(speed(null), undefined);
});
