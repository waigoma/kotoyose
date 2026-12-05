// Session status bar under the Chat composer.
// Pure formatting only — all metric formulas and thresholds live in ./chat-metrics.js.

import { el } from "../../core/dom.js";
import { count } from "../../core/format.js";
import { ESTIMATED_RATE_TITLE, formatGenerationRate, formatTtft } from "../../core/turn-metrics-model.js";
import { contextOccupancyTone, formatCompactTokens } from "./chat-metrics.js";

function pluralize(n, singular, plural) {
  return `${n} ${n === 1 ? singular : plural}`;
}

function formatContextSegment(context) {
  if (context && context.percent !== null && context.percent !== undefined) {
    return {
      text: `◔ ${context.percent}%`,
      title: `Context: ${count(context.tokens)} / ${count(context.window)} (${context.percent}%)`,
      tone: contextOccupancyTone(context.percent),
    };
  }
  if (context && context.tokens !== null && context.tokens !== undefined) {
    return {
      text: "◔ —",
      title: `Context: ${count(context.tokens)} tokens used (window unknown)`,
      tone: "",
    };
  }
  return {
    text: "◔ —",
    title: "Context usage unknown",
    tone: "",
  };
}

function formatTokensSegment(metrics) {
  if (metrics.totalTokens === null || metrics.totalTokens === undefined) {
    return {
      text: "— tokens",
      title: "Total session tokens (prompt + completion + cache)",
    };
  }
  const totalText = formatCompactTokens(metrics.totalTokens);
  const cached = typeof metrics.cachedTokens === "number" && metrics.cachedTokens > 0
    ? metrics.cachedTokens
    : null;
  const text = cached !== null
    ? `${totalText} tokens (${formatCompactTokens(cached)} cached)`
    : `${totalText} tokens`;
  const title = cached !== null
    ? `Total session tokens: ${count(metrics.totalTokens)} (${count(cached)} cache read)`
    : `Total session tokens: ${count(metrics.totalTokens)}`;
  return { text, title };
}

/** Build ordered status bar items from pre-computed session metrics. */
export function buildStatusItems(metrics) {
  const stepsKnown = metrics.stepsKnown !== false && metrics.stepCount !== null && metrics.stepCount !== undefined;
  const items = [
    { id: "turns", text: pluralize(metrics.turnCount, "turn", "turns"), priority: "primary" },
    {
      id: "steps",
      text: stepsKnown ? pluralize(metrics.stepCount, "step", "steps") : "— steps",
      title: stepsKnown ? "Total tool calls in session" : "Tool step count unavailable until turn events load",
      priority: "primary",
    },
  ];

  const ttft = formatTtft(metrics.ttftMs);
  const rate = formatGenerationRate(metrics.tokensPerSecond, metrics.estimated);
  if (ttft || rate) {
    const estimated = Boolean(rate && metrics.estimated);
    items.push({
      id: "speed",
      text: [ttft, rate].filter(Boolean).join(" · "),
      title: estimated ? ESTIMATED_RATE_TITLE : "Last turn generation metrics",
      priority: "secondary",
      ...(estimated ? { ttftText: ttft, rateText: rate } : {}),
    });
  }

  const tokens = formatTokensSegment(metrics);
  items.push({
    id: "tokens",
    text: tokens.text,
    title: tokens.title,
    priority: "primary",
  });

  if (metrics.cacheHitPercent !== null) {
    items.push({
      id: "cache",
      text: `cache ${metrics.cacheHitPercent}%`,
      title: "Session prompt cache hit rate",
      priority: "secondary",
    });
  }

  const ctx = formatContextSegment(metrics.context);
  items.push({
    id: "context",
    text: ctx.text,
    title: ctx.title,
    tone: ctx.tone,
    priority: "primary",
  });

  return items;
}

export function mountStatusBar() {
  const node = el("div", {
    class: "chat-status-bar mono",
    "aria-label": "Session metrics",
  });

  function update(metrics) {
    // A new chat has nothing to count yet: the bar appears with the first turn.
    node.hidden = !metrics.turnCount;
    const items = buildStatusItems(metrics);
    const children = [];
    items.forEach((item, index) => {
      if (index > 0) {
        const sepClass = item.priority === "secondary"
          ? "chat-status-sep chat-status-item--secondary"
          : "chat-status-sep";
        children.push(el("span", { class: sepClass, "aria-hidden": "true" }, " · "));
      }
      const classes = [
        "chat-status-item",
        item.priority === "secondary" ? "chat-status-item--secondary" : "",
        item.tone || "",
      ].filter(Boolean).join(" ");
      const content = item.rateText
        ? [
            ...(item.ttftText ? [item.ttftText, " · "] : []),
            el("span", { class: "chat-status-estimated" }, item.rateText),
          ]
        : [item.text];
      children.push(el("span", {
        class: classes,
        title: item.title || null,
        "data-metric": item.id,
      }, ...content));
    });
    node.replaceChildren(...children);
  }

  return { node, update };
}
