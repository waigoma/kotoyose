import assert from "node:assert/strict";
import test from "node:test";
import { ESTIMATED_RATE_TITLE, formatGenerationRate, formatTtft, generationRateDisplay } from "./turn-metrics-model.js";

test("formats precise, estimated and missing generation metrics", () => {
  assert.equal(formatTtft(1230), "TTFT 1.2s");
  assert.equal(formatTtft(9940), "TTFT 9.9s");
  assert.equal(formatTtft(9960), "TTFT 10s");
  assert.equal(formatTtft(10450), "TTFT 10s");
  assert.equal(formatTtft(null), null);
  assert.equal(formatGenerationRate(42.34, false), "42.3 tok/s");
  assert.equal(formatGenerationRate(42.34, true), "≈ 42 tok/s");
  assert.equal(formatGenerationRate(null, true), null);
});

test("Usage and Executions use persisted metrics and their estimate flag", () => {
  const legacy = { status: "completed", tokens_out: 99, duration_ms: 1000, tokens_source: "estimated" };
  assert.deepEqual(generationRateDisplay({ ...legacy, metrics: { tokens_per_second: 7, estimated: false } }),
    { text: "7.0 tok/s", title: null });
  assert.deepEqual(generationRateDisplay({ ...legacy, metrics: { tokens_per_second: 7, estimated: true } }),
    { text: "≈ 7 tok/s", title: ESTIMATED_RATE_TITLE });
  assert.equal(generationRateDisplay({ ...legacy, metrics: { tokens_per_second: null } }), null);
  assert.equal(generationRateDisplay({ ...legacy, metrics: null }), null);
});
