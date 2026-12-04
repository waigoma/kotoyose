import test from "node:test";
import assert from "node:assert/strict";
import { outputRate, throughputLabel } from "./format.js";

test("output rate is tokens_out over the turn's duration, only for finished turns", () => {
  assert.equal(outputRate({ status: "completed", tokens_out: 250, duration_ms: 20000 }), 12.5);
  assert.equal(outputRate({ status: "completed", tokens_out: 0, duration_ms: 1000 }), 0);
  assert.equal(outputRate({ status: "in_progress", tokens_out: 10, duration_ms: 1000 }), null);
  assert.equal(outputRate({ status: "completed", tokens_out: null, duration_ms: 1000 }), null);
  assert.equal(outputRate({ status: "completed", tokens_out: 10, duration_ms: 0 }), null);
  assert.equal(outputRate({ status: "completed", tokens_out: 10, duration_ms: null }), null);
  assert.equal(outputRate({ output_tokens_per_second: 3.25 }), 3.25);
});

test("throughput label marks estimated token counts", () => {
  assert.equal(throughputLabel({ status: "completed", tokens_out: 250, duration_ms: 20000 }), "12.5 tok/s");
  assert.equal(throughputLabel({ status: "completed", tokens_out: 250, duration_ms: 20000, tokens_source: "estimated" }), "~12.5 tok/s");
  assert.equal(throughputLabel({ status: "failed", tokens_out: 250, duration_ms: 20000 }), "—");
});
