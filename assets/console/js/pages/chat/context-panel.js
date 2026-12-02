// Context tab panel: occupancy ring, context_tokens / context_window, and breakdown rows.
// Consumes pre-computed metrics and shared tone thresholds from ./chat-metrics.js.

import { el, svgEl } from "../../core/dom.js";
import { count } from "../../core/format.js";
import { contextOccupancyTone } from "./chat-metrics.js";

const RING_SIZE = 88;
const RING_RADIUS = 36;
const RING_CIRCUMFERENCE = 2 * Math.PI * RING_RADIUS;

const BREAKDOWN_MISSING_HINT = Object.freeze({
  noTurns: "Static prompt, skill, sandbox, and MCP breakdown appears once a turn starts.",
  unavailable: "Context breakdown is not available for this session.",
});

function buildOccupancyRing(context) {
  const known = context.percent !== null && context.clampedRatio !== null;
  const dashOffset = known ? RING_CIRCUMFERENCE * (1 - context.clampedRatio) : RING_CIRCUMFERENCE;
  const tone = contextOccupancyTone(context.percent);
  const svg = svgEl("svg", {
    class: `chat-context-ring ${tone}`.trim(),
    width: RING_SIZE,
    height: RING_SIZE,
    viewBox: `0 0 ${RING_SIZE} ${RING_SIZE}`,
    "aria-hidden": "true",
  },
    svgEl("circle", {
      class: "chat-context-ring-track",
      cx: RING_SIZE / 2,
      cy: RING_SIZE / 2,
      r: RING_RADIUS,
      fill: "none",
      "stroke-width": 7,
    }),
    svgEl("circle", {
      class: "chat-context-ring-fill",
      cx: RING_SIZE / 2,
      cy: RING_SIZE / 2,
      r: RING_RADIUS,
      fill: "none",
      "stroke-width": 7,
      "stroke-linecap": "round",
      "stroke-dasharray": RING_CIRCUMFERENCE.toFixed(2),
      "stroke-dashoffset": dashOffset.toFixed(2),
    }));

  return el("div", { class: "chat-context-ring-wrap" },
    svg,
    el("span", { class: "chat-context-ring-label mono" }, known ? `${context.percent}%` : "—"));
}

function formatTokenValue(tokens) {
  return tokens !== null && tokens !== undefined ? `${count(tokens)} tokens` : "—";
}

function formatOccupancyHeader(context) {
  const hasTokens = context.tokens !== null && context.tokens !== undefined;
  const hasWindow = context.window !== null && context.window !== undefined;
  if (hasTokens && hasWindow) {
    return {
      numbers: `${count(context.tokens)} / ${count(context.window)}`,
      subtitle: `${context.percent}% of context window used`,
    };
  }
  if (hasTokens && !hasWindow) {
    return {
      numbers: `${count(context.tokens)} / —`,
      subtitle: "Context window unknown",
    };
  }
  if (!hasTokens && hasWindow) {
    return {
      numbers: `— / ${count(context.window)}`,
      subtitle: "Current context usage unknown",
    };
  }
  return {
    numbers: "—",
    subtitle: "Context occupancy unavailable for this session",
  };
}

function buildBreakdownList(breakdown) {
  const rows = breakdown.rows.map((row) =>
    el("div", { class: "chat-context-row" },
      el("span", { class: "chat-context-row-label" }, row.label),
      el("span", { class: "chat-context-row-val mono" }, formatTokenValue(row.tokens))));

  const mcpValue = breakdown.mcpServers.length > 0
    ? el("span", { class: "chat-context-mcp-val" },
      el("span", { class: "chips" }, breakdown.mcpServers.map((name) => el("span", { class: "chip mono" }, name))),
      el("span", { class: "small muted" }, "size unknown"))
    : el("span", { class: "chat-context-row-val small muted" },
      breakdown.available ? "None (size unknown)" : "—");

  rows.push(el("div", { class: "chat-context-row" },
    el("span", { class: "chat-context-row-label" }, "MCP servers"),
    mcpValue));

  rows.push(el("div", { class: "chat-context-row chat-context-row--remainder" },
    el("span", { class: "chat-context-row-label" }, "Conversation and CLI internals"),
    el("span", { class: "chat-context-row-val mono" }, formatTokenValue(breakdown.remainder))));

  return el("div", { class: "chat-context-breakdown" }, rows);
}

export function mountContextPanel() {
  const node = el("div", { class: "chat-context-panel" });

  function update(metrics) {
    const { context, breakdown } = metrics;
    const header = formatOccupancyHeader(context);

    const summaryCard = el("section", { class: "chat-context-summary" },
      buildOccupancyRing(context),
      el("div", { class: "chat-context-meta" },
        el("div", { class: "small muted" }, "Context occupancy"),
        el("div", { class: "chat-context-numbers mono" }, header.numbers),
        el("div", { class: "small muted" }, header.subtitle)));

    const missingHint = !breakdown.available
      ? el("p", { class: "hint" }, metrics.turnCount > 0
        ? BREAKDOWN_MISSING_HINT.unavailable
        : BREAKDOWN_MISSING_HINT.noTurns)
      : null;

    const breakdownCard = el("section", { class: "chat-context-section" },
      el("h2", { class: "chat-context-heading" }, "Breakdown"),
      buildBreakdownList(breakdown),
      missingHint);

    node.replaceChildren(summaryCard, breakdownCard);
  }

  return { node, update };
}
