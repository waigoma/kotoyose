import assert from "node:assert/strict";
import { test } from "node:test";
import {
  CONTEXT_TONE_THRESHOLDS,
  MIN_TOK_PER_SEC_ELAPSED_MS,
  mergeUsage,
  computeTokensPerSecond,
  computeCacheHit,
  computeContextOccupancy,
  computeContextBreakdown,
  computeSessionMetrics,
  contextOccupancyTone,
  formatCompactTokens,
} from "./chat-metrics.js";

test("mergeUsage preserves latest non-null context_tokens and context_window across events", () => {
  const first = mergeUsage(null, {
    object: "kotoyose.event",
    kind: "usage",
    prompt_tokens: 100,
    completion_tokens: 0,
    context_tokens: 4200,
    context_window: 200000,
  });
  assert.equal(first.context_tokens, 4200);
  assert.equal(first.context_window, 200000);

  // Later usage event without context fields must not erase them
  const second = mergeUsage(first, {
    object: "kotoyose.event",
    kind: "usage",
    prompt_tokens: 150,
    completion_tokens: 80,
    cache_read_tokens: 300,
    cache_write_tokens: 50,
  });
  assert.equal(second.prompt_tokens, 150);
  assert.equal(second.completion_tokens, 80);
  assert.equal(second.cache_read_tokens, 300);
  assert.equal(second.cache_write_tokens, 50);
  assert.equal(second.context_tokens, 4200);
  assert.equal(second.context_window, 200000);

  // Explicit null must not overwrite a known value; never synthesize zeros
  const third = mergeUsage(second, { context_tokens: null, context_window: undefined });
  assert.equal(third.context_tokens, 4200);
  assert.equal(third.context_window, 200000);

  // Missing fields remain absent (never synthesized as 0)
  const partial = mergeUsage(null, { prompt_tokens: 10, completion_tokens: 5 });
  assert.equal(partial.context_tokens, undefined);
  assert.equal(partial.context_window, undefined);
  assert.equal(partial.cache_read_tokens, undefined);
  assert.equal(partial.cache_write_tokens, undefined);
});

test("computeTokensPerSecond enforces 0.5 s floor and handles unknown cases", () => {
  assert.equal(MIN_TOK_PER_SEC_ELAPSED_MS, 500);
  assert.equal(computeTokensPerSecond({ completionTokens: 100, firstTokenAt: 1000, finishedAt: 1499 }), null);
  assert.equal(computeTokensPerSecond({ completionTokens: 100, firstTokenAt: 1000, finishedAt: 1500 }), 200);
  assert.equal(computeTokensPerSecond({ completionTokens: 120, firstTokenAt: 1000, finishedAt: 4000 }), 40);
  assert.equal(computeTokensPerSecond({ completionTokens: null, firstTokenAt: 1000, finishedAt: 4000 }), null);
  assert.equal(computeTokensPerSecond({ completionTokens: 50, firstTokenAt: null, finishedAt: 4000 }), null);
  assert.equal(computeTokensPerSecond({ completionTokens: 50, firstTokenAt: 1000, finishedAt: null }), null);
});


test("computeCacheHit computes ratio and hides when denominator is 0 or cache_read unknown", () => {
  const hit = computeCacheHit({ promptSum: 110, cacheReadSum: 200, cacheWriteSum: 100 });
  assert.equal(hit.percent, 49);
  assert.ok(Math.abs(hit.ratio - (200 / 410)) < 1e-9);

  // Explicit zero cache_read with positive denominator -> 0%
  const zeroHit = computeCacheHit({ promptSum: 500, cacheReadSum: 0, cacheWriteSum: 0 });
  assert.equal(zeroHit.percent, 0);

  // Denominator is 0 -> hidden (null)
  assert.equal(computeCacheHit({ promptSum: 0, cacheReadSum: 0, cacheWriteSum: 0 }), null);

  // Cache fields never reported -> unknown/hidden (null), never synthesized as 0%
  assert.equal(computeCacheHit({ promptSum: 500, cacheReadSum: null, cacheWriteSum: 0 }), null);
});

test("computeContextOccupancy returns null percent when either value is unknown", () => {
  const known = computeContextOccupancy(50000, 200000);
  assert.equal(known.tokens, 50000);
  assert.equal(known.window, 200000);
  assert.equal(known.percent, 25);
  assert.equal(known.clampedRatio, 0.25);

  // Over 100% clamps ring ratio to 1 while preserving true percentage
  const over = computeContextOccupancy(220000, 200000);
  assert.equal(over.percent, 110);
  assert.equal(over.clampedRatio, 1);

  // Unknown window or tokens -> null percent
  assert.equal(computeContextOccupancy(50000, null).percent, null);
  assert.equal(computeContextOccupancy(null, 200000).percent, null);
  assert.equal(computeContextOccupancy(50000, 0).percent, null);
});

test("computeContextBreakdown computes Conversation and CLI internals remainder", () => {
  const bd = computeContextBreakdown(1000, {
    system_prompt_tokens: 120,
    skills_tokens: 40,
    sandbox_tokens: 10,
    mcp_servers: ["fs", "git"],
  });
  assert.equal(bd.available, true);
  assert.equal(bd.knownSum, 170);
  assert.equal(bd.remainder, 830);
  assert.deepEqual(bd.mcpServers, ["fs", "git"]);
  assert.deepEqual(
    bd.rows.map((r) => [r.label, r.tokens]),
    [
      ["System prompt", 120],
      ["Skills", 40],
      ["Sandbox note", 10],
    ],
  );

  // Unknown context_tokens -> remainder is null
  const unknownCtx = computeContextBreakdown(null, {
    system_prompt_tokens: 120,
    skills_tokens: 40,
    sandbox_tokens: 10,
    mcp_servers: ["fs"],
  });
  assert.equal(unknownCtx.remainder, null);

  // Clamp remainder at 0 if estimated static tokens exceed reported context_tokens
  const clamped = computeContextBreakdown(50, { system_prompt_tokens: 100 });
  assert.equal(clamped.remainder, 0);
});

test("computeSessionMetrics aggregates two turns with events, usage merging, and latest context", () => {
  const turns = [
    {
      id: 1,
      model: "claude-sonnet",
      received_at: "2026-12-02T10:00:00Z",
      duration_ms: 1500,
      tokens_in: 100,
      tokens_out: 50,
    },
    {
      id: 2,
      model: "claude-sonnet",
      received_at: "2026-12-02T10:01:00Z",
      started_at: 10000,
      first_token_at: 11000,
      finished_at: 13000,
      duration_ms: 3000,
      metrics: { ttft_ms: 1000, tokens_per_second: 20, estimated: false },
      tokens_in: 10,
      tokens_out: 40,
    },
  ];
  const eventsByTurnId = new Map([
    [1, [
      { seq: 0, kind: "turn_started", payload: { type: "turn_started", context_breakdown: { system_prompt_tokens: 100, skills_tokens: 20, sandbox_tokens: 5, mcp_servers: ["fs"] } } },
      { seq: 1, kind: "tool_call", payload: { type: "tool_call", id: "tc-1", name: "Read", kind: "read", title: "Read a.js" } },
      { seq: 2, kind: "tool_result", payload: { type: "tool_result", id: "tc-1", ok: true } },
      { seq: 3, kind: "usage", payload: { type: "usage", prompt_tokens: 100, completion_tokens: 50, cache_read_tokens: 0, cache_write_tokens: 100, context_tokens: 200, context_window: 1000 } },
    ]],
    [2, [
      { seq: 0, kind: "turn_started", payload: { type: "turn_started", context_breakdown: { system_prompt_tokens: 120, skills_tokens: 30, sandbox_tokens: 10, mcp_servers: ["fs", "git"] } } },
      { seq: 1, kind: "tool_call", payload: { type: "tool_call", id: "tc-2", name: "Bash", kind: "execute", title: "Run test" } },
      { seq: 2, kind: "tool_call", payload: { type: "tool_call", id: "tc-3", name: "Edit", kind: "edit", title: "Edit a.js" } },
      // First usage sets context fields; second usage omits them and must not erase them
      { seq: 3, kind: "usage", payload: { type: "usage", context_tokens: 450, context_window: 1000 } },
      { seq: 4, kind: "usage", payload: { type: "usage", prompt_tokens: 10, completion_tokens: 40, cache_read_tokens: 200, cache_write_tokens: 0 } },
    ]],
  ]);

  const metrics = computeSessionMetrics(turns, eventsByTurnId);
  assert.equal(metrics.turnCount, 2);
  assert.equal(metrics.stepCount, 3);
  // Total tokens = (100+50+0+100) + (10+40+200+0) = 500
  assert.equal(metrics.totalTokens, 500);
  // Last turn tok/s = 40 / 2.0s = 20
  assert.equal(metrics.tokensPerSecond, 20);
  // Cache = 200 / (100+0+100 + 10+200+0) = 200 / 410 = 48.78% -> 49%
  assert.equal(metrics.cacheHitPercent, 49);
  assert.equal(metrics.context.tokens, 450);
  assert.equal(metrics.context.window, 1000);
  assert.equal(metrics.context.percent, 45);
  // Breakdown from latest turn_started: 120+30+10 = 160 -> remainder = 450 - 160 = 290
  assert.equal(metrics.breakdown.knownSum, 160);
  assert.equal(metrics.breakdown.remainder, 290);
  assert.deepEqual(metrics.breakdown.mcpServers, ["fs", "git"]);
});

test("computeSessionMetrics returns null for unknown metrics on empty session", () => {
  const metrics = computeSessionMetrics([]);
  assert.equal(metrics.turnCount, 0);
  assert.equal(metrics.stepCount, 0);
  assert.equal(metrics.totalTokens, null);
  assert.equal(metrics.tokensPerSecond, null);
  assert.equal(metrics.cacheHitPercent, null);
  assert.equal(metrics.context.tokens, null);
  assert.equal(metrics.context.window, null);
  assert.equal(metrics.context.percent, null);
  assert.equal(metrics.breakdown.available, false);
  assert.equal(metrics.breakdown.remainder, null);
});

test("computeContextBreakdown returns null remainder when breakdown is absent even if context_tokens is known", () => {
  const absent = computeContextBreakdown(102751, null);
  assert.equal(absent.available, false);
  assert.equal(absent.remainder, null, "Must not claim all context_tokens as Conversation when breakdown is absent");
});

test("contextOccupancyTone uses shared 75/90 threshold table and formatCompactTokens formats readable counts", () => {
  assert.ok(Array.isArray(CONTEXT_TONE_THRESHOLDS));
  assert.equal(contextOccupancyTone(null), "");
  assert.equal(contextOccupancyTone(74), "");
  assert.equal(contextOccupancyTone(75), "is-warning");
  assert.equal(contextOccupancyTone(89), "is-warning");
  assert.equal(contextOccupancyTone(90), "is-critical");
  assert.equal(formatCompactTokens(500), "500");
  assert.equal(formatCompactTokens(1500), "1.5k");
  assert.equal(formatCompactTokens(511644), "512k");
  assert.equal(formatCompactTokens(488000), "488k");
});

test("inclusive input counts cached tokens once and unknown reads do not dilute cache hits", () => {
  const metrics = computeSessionMetrics([
    { usage: { prompt_tokens: 100, completion_tokens: 5, cache_read_tokens: 90, input_includes_cache: true } },
    { usage: { prompt_tokens: 200, cache_read_tokens: 0, cache_read_unknown: true } },
  ]);
  assert.equal(metrics.totalTokens, 305);
  assert.equal(metrics.cacheHitPercent, 90);
});

test("history reads the context breakdown from interaction metadata", () => {
  const result = computeSessionMetrics([{
    usage: { context_tokens: 90, context_window: 200 },
    metadata: { context_breakdown: { system_prompt_tokens: 12, mcp_servers: ["fs"] } },
  }]);
  assert.equal(result.breakdown.rows[0].tokens, 12);
  assert.deepEqual(result.breakdown.mcpServers, ["fs"]);
});

test("server metrics supersede provisional rates including a null rate", () => {
  const turn = { _turnRecord: {
    status: "running",
    firstTokenAt: Date.now() - 1000,
    usage: { completion_tokens: 10 },
  } };
  assert.ok(computeSessionMetrics([turn]).tokensPerSecond > 0);
  turn._turnRecord.metrics = { tokens_per_second: 42.3, ttft_ms: 1200, estimated: true };
  const metrics = computeSessionMetrics([turn]);
  assert.equal(metrics.tokensPerSecond, 42.3);
  assert.equal(metrics.ttftMs, 1200);
  assert.equal(metrics.estimated, true);
  turn._turnRecord.metrics = { tokens_per_second: null };
  assert.equal(computeSessionMetrics([turn]).tokensPerSecond, null);
  turn._turnRecord.metrics = null;
  turn._turnRecord.status = "completed";
  assert.equal(computeSessionMetrics([turn]).tokensPerSecond, null);
});
