// Pure, DOM-free session metric and context-breakdown calculations for Console Chat.
// All formulas (steps, tok/s with 0.5 s floor, tokens, cache %, context %, remainder, tone thresholds) live here.

import { normalizeToolEvent } from "./tool-event.js";
import { resolveHistoricalTurnStatus } from "./turn-status.js";

/** Minimum elapsed time (ms) between first token and completion required to report tok/s. */
export const MIN_TOK_PER_SEC_ELAPSED_MS = 500;

/** Shared context occupancy tone thresholds (ordered highest-first, policy as data). */
export const CONTEXT_TONE_THRESHOLDS = Object.freeze([
  Object.freeze({ minPercent: 90, tone: "is-critical" }),
  Object.freeze({ minPercent: 75, tone: "is-warning" }),
]);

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

/** Return the shared CSS tone class (`"is-critical"`, `"is-warning"`, or `""`) for occupancy %. */
export function contextOccupancyTone(percent) {
  if (typeof percent !== "number" || !Number.isFinite(percent)) return "";
  for (const entry of CONTEXT_TONE_THRESHOLDS) {
    if (percent >= entry.minPercent) return entry.tone;
  }
  return "";
}

/** Format token counts compactly for the status bar (exact below 1,000; 1.5k / 512k / 1.2M above). */
export function formatCompactTokens(value) {
  const num = finiteNumber(value);
  if (num === null) return "—";
  if (num < 1000) return String(Math.round(num));
  if (num < 10_000) return `${(num / 1000).toFixed(1).replace(/\.0$/, "")}k`;
  if (num < 1_000_000) return `${Math.round(num / 1000)}k`;
  return `${(num / 1_000_000).toFixed(1).replace(/\.0$/, "")}M`;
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
  if ((next?.input_includes_cache ?? prev?.input_includes_cache) === true) {
    merged.input_includes_cache = true;
  }
  const cacheReadUnknown = next?.cache_read_unknown === true
    || (finiteNumber(next?.cache_read_tokens) === null && prev?.cache_read_unknown === true);
  if (cacheReadUnknown) {
    delete merged.cache_read_tokens;
    merged.cache_read_unknown = true;
  }
  return hasField || cacheReadUnknown ? merged : null;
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

/**
 * Resolve the single canonical event array for a turn without double-counting,
 * along with whether the events for this turn are known (`known: boolean`).
 */
export function resolveTurnEventsEntry(turn, eventsByTurnId = null) {
  if (!turn || typeof turn !== "object") return { events: [], known: true };
  if (turn.id != null && eventsByTurnId?.has?.(turn.id)) {
    const cached = eventsByTurnId.get(turn.id);
    if (Array.isArray(cached)) return { events: cached, known: true };
    if (cached && typeof cached === "object") {
      if (cached.status === "loaded" && Array.isArray(cached.items)) {
        return { events: cached.items, known: true };
      }
      return { events: [], known: false };
    }
  }
  if (Array.isArray(turn.events) && turn.events.length > 0) return { events: turn.events, known: true };
  const rec = turn._turnRecord || null;
  if (Array.isArray(rec?.eventLog) && rec.eventLog.length > 0) return { events: rec.eventLog, known: true };
  if (Array.isArray(rec?.events) && rec.events.length > 0) return { events: rec.events, known: true };
  if (rec) return { events: [], known: true };
  if (Array.isArray(turn.eventLog) && turn.eventLog.length > 0) return { events: turn.eventLog, known: true };
  if (Array.isArray(turn.events)) return { events: turn.events, known: true };
  // Historical turn with a DB id whose events have not been provided in eventsByTurnId
  if (turn.id != null && eventsByTurnId != null) {
    return { events: [], known: false };
  }
  return { events: [], known: true };
}

/** Resolve the single canonical event array for a turn without double-counting. */
export function resolveTurnEvents(turn, eventsByTurnId = null) {
  return resolveTurnEventsEntry(turn, eventsByTurnId).events;
}

/** Extract normalized metrics, usage, context breakdown, and step count for a single turn. */
export function extractTurnSummary(turn, rawEvents = null, { eventsKnown = true } = {}) {
  const rec = turn?._turnRecord || null;
  const events = Array.isArray(rawEvents) ? rawEvents : resolveTurnEvents(turn);

  let usage = usageFromTurnFields(turn);
  let contextBreakdown = rec?.contextBreakdown
    || turn?.context_breakdown
    || turn?.metadata?.context_breakdown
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
    status: rec?.status || resolveHistoricalTurnStatus(turn, events) || null,
    startedAt,
    firstTokenAt,
    finishedAt,
    durationMs,
    usage,
    contextBreakdown,
    stepCount,
    eventsKnown: Boolean(eventsKnown),
    events,
  };
}

/**
 * Compute completion throughput (tok/s) for a turn.
 * Measures from the first streamed token. When that span is unknown or shorter than 0.5 s
 * (providers that send the answer in one chunk at the end, e.g. ACP agents), falls back to the
 * whole turn from `startedAt`, like the Usage page does.
 * Returns null when completion tokens or timestamps are unknown, or every span is under 0.5 s.
 */
export function computeTokensPerSecond({ completionTokens, firstTokenAt, finishedAt, startedAt = null }) {
  const completion = finiteNumber(completionTokens);
  const endMs = toEpochMs(finishedAt);
  if (completion === null || completion < 0 || endMs === null) return null;
  for (const from of [firstTokenAt, startedAt]) {
    const fromMs = toEpochMs(from);
    if (fromMs === null) continue;
    const elapsedMs = endMs - fromMs;
    if (elapsedMs >= MIN_TOK_PER_SEC_ELAPSED_MS) return completion / (elapsedMs / 1000);
  }
  return null;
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
 * "Conversation and CLI internals" remainder (`context_tokens − Σ known`) ONLY when both
 * `context_tokens` and the static breakdown are known.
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
  const remainder = hasBreakdown && ctxTokens !== null ? Math.max(0, ctxTokens - knownSum) : null;

  return {
    available: hasBreakdown,
    rows,
    knownSum,
    mcpServers,
    remainder,
  };
}

function getMemoizedTurnSummary(turn, eventsByTurnId, memo) {
  const { events, known } = resolveTurnEventsEntry(turn, eventsByTurnId);
  const rec = turn?._turnRecord || null;
  const version = rec?.insightsVersion ?? null;
  const eventCount = events.length;

  if (memo && turn && typeof turn === "object") {
    const cached = memo.get(turn);
    if (
      cached
      && cached.eventsRef === events
      && cached.eventCount === eventCount
      && cached.known === known
      && cached.recRef === rec
      && cached.version === version
      && cached.usageRef === turn.usage
      && cached.breakdownRef === turn.context_breakdown
    ) {
      return cached.summary;
    }
  }

  const summary = extractTurnSummary(turn, events, { eventsKnown: known });
  if (memo && turn && typeof turn === "object") {
    memo.set(turn, {
      eventsRef: events,
      eventCount,
      known,
      recRef: rec,
      version,
      usageRef: turn.usage,
      breakdownRef: turn.context_breakdown,
      summary,
    });
  }
  return summary;
}

/**
 * Compute all session-level metrics (for the Status bar, Context tab, and Trajectory headers).
 */
export function computeSessionMetrics(turns = [], eventsByTurnId = null, { memo = null } = {}) {
  const list = Array.isArray(turns) ? turns : [];
  const turnSummaries = list.map((turn) => getMemoizedTurnSummary(turn, eventsByTurnId, memo));

  let stepCountSum = 0;
  let allStepsKnown = true;
  let totalTokensSum = 0;
  let hasAnyTokens = false;
  let promptSum = 0;
  let cacheReadSum = null;
  let cacheWriteSum = 0;
  let latestUsage = null;
  let latestBreakdown = null;

  for (const summary of turnSummaries) {
    if (!summary.eventsKnown) allStepsKnown = false;
    stepCountSum += summary.stepCount;
    if (summary.contextBreakdown) latestBreakdown = summary.contextBreakdown;

    const u = summary.usage;
    if (!u) continue;
    latestUsage = u;

    const prompt = finiteNumber(u.prompt_tokens);
    const c = finiteNumber(u.completion_tokens);
    const cr = finiteNumber(u.cache_read_tokens);
    const cw = finiteNumber(u.cache_write_tokens);
    const p = prompt === null ? null : UNCACHED_INPUT[String(u.input_includes_cache === true)](prompt, cr);
    if (p !== null || c !== null || cr !== null || cw !== null) {
      hasAnyTokens = true;
      totalTokensSum += (p ?? 0) + (c ?? 0) + (cr ?? 0) + (cw ?? 0);
    }
    if (cr !== null) {
      promptSum += p ?? 0;
      cacheWriteSum += cw ?? 0;
      cacheReadSum = (cacheReadSum ?? 0) + cr;
    }
  }

  const lastTurn = turnSummaries.length > 0 ? turnSummaries[turnSummaries.length - 1] : null;
  const tokensPerSecond = lastTurn
    ? computeTokensPerSecond({
      completionTokens: lastTurn.usage?.completion_tokens ?? null,
      firstTokenAt: lastTurn.firstTokenAt,
      finishedAt: lastTurn.finishedAt,
      startedAt: lastTurn.startedAt,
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
    stepsKnown: allStepsKnown,
    stepCount: allStepsKnown ? stepCountSum : null,
    totalTokens: hasAnyTokens ? totalTokensSum : null,
    cachedTokens: cacheReadSum,
    tokensPerSecond,
    cacheHitRatio: cacheHit ? cacheHit.ratio : null,
    cacheHitPercent: cacheHit ? cacheHit.percent : null,
    context,
    breakdown,
    turnSummaries,
  };
}

const UNCACHED_INPUT = Object.freeze({
  true: (prompt, read) => Math.max(0, prompt - (read ?? 0)),
  false: (prompt) => prompt,
});
