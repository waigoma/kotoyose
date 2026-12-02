// Pure, DOM-free session metric and context-breakdown calculations for Console Chat.
// All formulas (steps, tok/s with 0.5 s floor, tokens, cache %, context %, remainder) live here.

import { normalizeToolEvent } from "./tool-event.js";

/** Minimum elapsed time (ms) between first token and completion required to report tok/s. */
export const MIN_TOK_PER_SEC_ELAPSED_MS = 500;

const USAGE_NUMERIC_FIELDS = Object.freeze([
  "prompt_tokens",
  "completion_tokens",
  "cache_read_tokens",
  "cache_write_tokens",
  "context_tokens",
  "context_window",
  "cost_usd",
]);

/** Static rows from `turn_started.context_breakdown` (data-driven policy table). */
export const CONTEXT_BREAKDOWN_ROWS = Object.freeze([
  Object.freeze({ id: "system_prompt", key: "system_prompt_tokens", label: "System prompt" }),
  Object.freeze({ id: "skills", key: "skills_tokens", label: "Skills" }),
  Object.freeze({ id: "sandbox_note", key: "sandbox_tokens", label: "Sandbox note" }),
]);

function finiteNumber(value) {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

/** Convert an epoch-ms number or ISO date string to epoch ms, or null if unknown. */
export function toEpochMs(value) {
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string" && value.trim()) {
    const parsed = Date.parse(value);
    if (Number.isFinite(parsed)) return parsed;
  }
  return null;
}

/**
 * Merge usage fields across events within a turn.
 * Keeps the latest non-null value for each numeric field (especially `context_tokens` and
 * `context_window`), and never synthesizes zeros for absent fields.
 */
export function mergeUsage(prev, next) {
  const merged = {};
  let hasField = false;
  for (const field of USAGE_NUMERIC_FIELDS) {
    const nextVal = finiteNumber(next?.[field]);
    const prevVal = finiteNumber(prev?.[field]);
    if (nextVal !== null) {
      merged[field] = nextVal;
      hasField = true;
    } else if (prevVal !== null) {
      merged[field] = prevVal;
      hasField = true;
    }
  }
  return hasField ? merged : null;
}

function usageFromTurnFields(turn) {
  if (!turn || typeof turn !== "object") return null;
  let usage = mergeUsage(null, {
    prompt_tokens: finiteNumber(turn.tokens_in),
    completion_tokens: finiteNumber(turn.tokens_out),
    cache_read_tokens: finiteNumber(turn.cache_read_tokens),
    cache_write_tokens: finiteNumber(turn.cache_write_tokens),
    context_tokens: finiteNumber(turn.context_tokens),
    context_window: finiteNumber(turn.context_window),
    cost_usd: finiteNumber(turn.cost_usd),
  });
  if (turn.metadata && typeof turn.metadata === "object" && turn.metadata.usage) {
    usage = mergeUsage(usage, turn.metadata.usage);
  }
  if (turn.usage && typeof turn.usage === "object") {
    usage = mergeUsage(usage, turn.usage);
  }
  return usage;
}

function extractEventPayload(raw) {
  if (!raw || typeof raw !== "object") return null;
  return raw.payload && typeof raw.payload === "object" ? raw.payload : raw;
}

/** Resolve the single canonical event array for a turn without double-counting. */
export function resolveTurnEvents(turn, eventsByTurnId = null) {
  if (!turn || typeof turn !== "object") return [];
  if (turn.id != null && eventsByTurnId?.has?.(turn.id)) {
    const cached = eventsByTurnId.get(turn.id);
    if (Array.isArray(cached)) return cached;
  }
  if (Array.isArray(turn.events) && turn.events.length > 0) return turn.events;
  const rec = turn._turnRecord || null;
  if (Array.isArray(rec?.eventLog) && rec.eventLog.length > 0) return rec.eventLog;
  if (Array.isArray(rec?.events) && rec.events.length > 0) return rec.events;
  if (Array.isArray(turn.eventLog) && turn.eventLog.length > 0) return turn.eventLog;
  if (Array.isArray(turn.events)) return turn.events;
  return [];
}

/** Extract normalized metrics, usage, context breakdown, and step count for a single turn. */
export function extractTurnSummary(turn, rawEvents = null) {
  const rec = turn?._turnRecord || null;
  const events = Array.isArray(rawEvents) ? rawEvents : resolveTurnEvents(turn);

  let usage = usageFromTurnFields(turn);
  let contextBreakdown = rec?.contextBreakdown
    || turn?.context_breakdown
    || turn?.contextBreakdown
    || null;
  let stepCount = 0;

  for (const raw of events) {
    const ev = normalizeToolEvent(raw);
    const payload = extractEventPayload(raw);
    if (ev.eventKind === "tool_call") {
      stepCount += 1;
    } else if (ev.eventKind === "usage" && payload) {
      usage = mergeUsage(usage, payload);
    } else if (ev.eventKind === "turn_started" && payload?.context_breakdown) {
      contextBreakdown = payload.context_breakdown;
    }
  }

  if (rec?.usage) {
    usage = mergeUsage(usage, rec.usage);
  }

  const startedAt = toEpochMs(rec?.startedAt ?? turn?.startedAt ?? turn?.started_at ?? turn?.received_at);
  const firstTokenAt = toEpochMs(rec?.firstTokenAt ?? turn?.firstTokenAt ?? turn?.first_token_at);
  const finishedAt = toEpochMs(rec?.finishedAt ?? turn?.finishedAt ?? turn?.finished_at ?? turn?.completed_at);
  const explicitDuration = finiteNumber(turn?.duration_ms ?? turn?.latency_ms);
  const durationMs = explicitDuration !== null
    ? Math.max(0, explicitDuration)
    : (startedAt !== null && finishedAt !== null ? Math.max(0, finishedAt - startedAt) : null);

  return {
    id: turn?.id ?? rec?.interactionId ?? null,
    model: rec?.resolvedModel || rec?.model || turn?.model || null,
    startedAt,
    firstTokenAt,
    finishedAt,
    durationMs,
    usage,
    contextBreakdown,
    stepCount,
    events,
  };
}

/**
 * Compute completion throughput (tok/s) for a turn.
 * Returns null when completion tokens or timestamps are unknown, or elapsed < 0.5 s.
 */
export function computeTokensPerSecond({ completionTokens, firstTokenAt, finishedAt }) {
  const completion = finiteNumber(completionTokens);
  const firstMs = toEpochMs(firstTokenAt);
  const endMs = toEpochMs(finishedAt);
  if (completion === null || completion < 0 || firstMs === null || endMs === null) return null;
  const elapsedMs = endMs - firstMs;
  if (elapsedMs < MIN_TOK_PER_SEC_ELAPSED_MS) return null;
  return completion / (elapsedMs / 1000);
}

/**
 * Compute session cache hit rate: Σcache_read / Σ(prompt + cache_read + cache_write).
 * Returns null when denominator is 0 or `cacheReadSum` is unknown (null).
 */
export function computeCacheHit({ promptSum, cacheReadSum, cacheWriteSum }) {
  const read = finiteNumber(cacheReadSum);
  if (read === null) return null;
  const prompt = finiteNumber(promptSum) ?? 0;
  const write = finiteNumber(cacheWriteSum) ?? 0;
  const denom = prompt + read + write;
  if (denom <= 0) return null;
  const ratio = read / denom;
  return {
    ratio,
    percent: Math.round(ratio * 100),
  };
}

/**
 * Compute context occupancy from `context_tokens` and `context_window`.
 * `ratio`, `clampedRatio`, and `percent` stay null when either input is unknown or window <= 0.
 */
export function computeContextOccupancy(contextTokens, contextWindow) {
  const tokens = finiteNumber(contextTokens);
  const window = finiteNumber(contextWindow);
  if (tokens === null || window === null || window <= 0) {
    return { tokens, window, ratio: null, clampedRatio: null, percent: null };
  }
  const ratio = tokens / window;
  return {
    tokens,
    window,
    ratio,
    clampedRatio: Math.max(0, Math.min(1, ratio)),
    percent: Math.round(ratio * 100),
  };
}

/**
 * Compute Context tab breakdown rows from `turn_started.context_breakdown` plus the
 * "Conversation and CLI internals" remainder (`context_tokens − Σ known`) when `context_tokens` is known.
 */
export function computeContextBreakdown(contextTokens, rawBreakdown) {
  const hasBreakdown = Boolean(rawBreakdown && typeof rawBreakdown === "object");
  const rows = CONTEXT_BREAKDOWN_ROWS.map((spec) => ({
    id: spec.id,
    label: spec.label,
    tokens: hasBreakdown ? finiteNumber(rawBreakdown[spec.key]) : null,
  }));
  const knownSum = rows.reduce((sum, row) => sum + (row.tokens ?? 0), 0);
  const mcpServers = hasBreakdown && Array.isArray(rawBreakdown.mcp_servers)
    ? rawBreakdown.mcp_servers.filter((name) => typeof name === "string" && name.trim().length > 0)
    : [];
  const ctxTokens = finiteNumber(contextTokens);
  const remainder = ctxTokens !== null ? Math.max(0, ctxTokens - knownSum) : null;

  return {
    available: hasBreakdown,
    rows,
    knownSum,
    mcpServers,
    remainder,
  };
}

/**
 * Compute all session-level metrics (for the Status bar, Context tab, and Trajectory headers).
 */
export function computeSessionMetrics(turns = [], eventsByTurnId = null) {
  const list = Array.isArray(turns) ? turns : [];
  const turnSummaries = list.map((turn) => extractTurnSummary(turn, resolveTurnEvents(turn, eventsByTurnId)));

  let stepCount = 0;
  let totalTokensSum = 0;
  let hasAnyTokens = false;
  let promptSum = 0;
  let cacheReadSum = null;
  let cacheWriteSum = 0;
  let latestUsage = null;
  let latestBreakdown = null;

  for (const summary of turnSummaries) {
    stepCount += summary.stepCount;
    if (summary.contextBreakdown) latestBreakdown = summary.contextBreakdown;

    const u = summary.usage;
    if (!u) continue;
    latestUsage = u;

    const p = finiteNumber(u.prompt_tokens);
    const c = finiteNumber(u.completion_tokens);
    const cr = finiteNumber(u.cache_read_tokens);
    const cw = finiteNumber(u.cache_write_tokens);
    if (p !== null || c !== null || cr !== null || cw !== null) {
      hasAnyTokens = true;
      totalTokensSum += (p ?? 0) + (c ?? 0) + (cr ?? 0) + (cw ?? 0);
    }
    if (p !== null) promptSum += p;
    if (cr !== null) {
      cacheReadSum = (cacheReadSum ?? 0) + cr;
    }
    if (cw !== null) cacheWriteSum += cw;
  }

  const lastTurn = turnSummaries.length > 0 ? turnSummaries[turnSummaries.length - 1] : null;
  const tokensPerSecond = lastTurn
    ? computeTokensPerSecond({
      completionTokens: lastTurn.usage?.completion_tokens ?? null,
      firstTokenAt: lastTurn.firstTokenAt,
      finishedAt: lastTurn.finishedAt,
    })
    : null;

  const cacheHit = computeCacheHit({ promptSum, cacheReadSum, cacheWriteSum });
  const context = computeContextOccupancy(
    latestUsage?.context_tokens ?? null,
    latestUsage?.context_window ?? null,
  );
  const breakdown = computeContextBreakdown(context.tokens, latestBreakdown);

  return {
    turnCount: turnSummaries.length,
    stepCount,
    totalTokens: hasAnyTokens ? totalTokensSum : null,
    tokensPerSecond,
    cacheHitRatio: cacheHit ? cacheHit.ratio : null,
    cacheHitPercent: cacheHit ? cacheHit.percent : null,
    context,
    breakdown,
    turnSummaries,
  };
}
