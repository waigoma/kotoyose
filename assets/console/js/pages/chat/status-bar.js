// Session status bar under the Chat composer.
// Pure formatting only — all metric formulas live in ./chat-metrics.js.

import { el } from "../../core/dom.js";
import { count } from "../../core/format.js";

function pluralize(n, singular, plural) {
  return `${n} ${n === 1 ? singular : plural}`;
}

function formatContextSegment(context) {
  if (context && context.percent !== null && context.percent !== undefined) {
    return {
      text: `◔ ${context.percent}%`,
      title: `Context: ${count(context.tokens)} / ${count(context.window)} (${context.percent}%)`,
      tone: context.percent >= 90 ? "is-critical" : (context.percent >= 75 ? "is-warning" : ""),
    };
  }
  return {
    text: "◔ —",
    title: "Context usage unknown",
    tone: "",
  };
}

/** Build ordered status bar items from pre-computed session metrics. */
export function buildStatusItems(metrics) {
  const items = [
    { id: "turns", text: pluralize(metrics.turnCount, "turn", "turns"), priority: "primary" },
    { id: "steps", text: pluralize(metrics.stepCount, "step", "steps"), priority: "primary" },
  ];

  if (metrics.tokensPerSecond !== null) {
    items.push({
      id: "speed",
      text: `${metrics.tokensPerSecond.toFixed(1)} tok/s`,
      title: "Last turn completion throughput",
      priority: "secondary",
    });
  }

  items.push({
    id: "tokens",
    text: metrics.totalTokens !== null ? `${count(metrics.totalTokens)} tokens` : "— tokens",
    title: "Total session tokens (prompt + completion + cache)",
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
      children.push(el("span", {
        class: classes,
        title: item.title || null,
        "data-metric": item.id,
      }, item.text));
    });
    node.replaceChildren(...children);
  }

  return { node, update };
}
