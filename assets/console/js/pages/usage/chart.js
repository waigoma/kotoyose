// Hourly activity chart: axis maths and the SVG bar chart (no dependencies).

import { card } from "../../components/card.js";
import { errorState, loadingState } from "../../components/states.js";
import { el, svgEl } from "../../core/dom.js";
import { count, hourLabel } from "../../core/format.js";

// Remembered across visits to the page.
let selectedMetric = "requests";

export function niceAxisMax(rawMax) {
  if (rawMax <= 0) return 4;
  if (rawMax <= 4) return 4;
  const magnitude = 10 ** Math.floor(Math.log10(rawMax));
  const scaled = rawMax / magnitude;
  if (scaled <= 1) return magnitude;
  if (scaled <= 2) return 2 * magnitude;
  if (scaled <= 5) return 5 * magnitude;
  return 10 * magnitude;
}

export function compactAxisValue(value) {
  if (value >= 1_000_000) return `${(value / 1_000_000).toFixed(value % 1_000_000 === 0 ? 0 : 1)}M`;
  if (value >= 1_000) return `${(value / 1_000).toFixed(value % 1_000 === 0 ? 0 : 1)}k`;
  return String(value);
}

export function buildHourlySvg(items, metric) {
  const width = 840;
  const height = 220;
  const padLeft = 52;
  const padRight = 16;
  const padTop = 16;
  const padBottom = 28;
  const plotW = width - padLeft - padRight;
  const plotH = height - padTop - padBottom;
  const field = metric === "tokens_out" ? "tokens_out" : "requests";
  const seriesLabel = metric === "tokens_out" ? "Output tokens per hour" : "Requests per hour";

  const values = items.map((item) => Number(item[field] || 0));
  const rawMax = Math.max(0, ...values);
  const yMax = niceAxisMax(rawMax);
  const gridSteps = 4;

  const gridNodes = [];
  for (let step = 0; step <= gridSteps; step += 1) {
    const ratio = step / gridSteps;
    const y = padTop + plotH - ratio * plotH;
    const tickVal = Math.round(ratio * yMax);
    gridNodes.push(
      svgEl("line", {
        x1: padLeft,
        y1: y,
        x2: width - padRight,
        y2: y,
        stroke: "var(--hairline)",
        "stroke-width": "1",
      }),
      svgEl("text", {
        x: padLeft - 8,
        y: y + 4,
        "text-anchor": "end",
        fill: "var(--text-3)",
        "font-family": "var(--font-mono)",
        "font-size": "11",
      }, compactAxisValue(tickVal)),
    );
  }

  const slotCount = Math.max(1, items.length);
  const slotW = plotW / slotCount;
  const barW = Math.max(6, slotW - 8);
  const barNodes = [];
  const xLabelNodes = [];

  items.forEach((item, index) => {
    const value = Number(item[field] || 0);
    const x = padLeft + index * slotW + (slotW - barW) / 2;
    const centerX = padLeft + index * slotW + slotW / 2;
    const tooltip = `${hourLabel(item.hour)} · ${count(item.requests)} req · ${count(item.tokens_out)} out tok`;

    if (value > 0) {
      const barH = Math.max(2, (value / yMax) * plotH);
      const y = padTop + plotH - barH;
      barNodes.push(
        svgEl("rect", {
          x: x.toFixed(1),
          y: y.toFixed(1),
          width: barW.toFixed(1),
          height: barH.toFixed(1),
          rx: "2",
          fill: "var(--accent)",
        }, svgEl("title", {}, tooltip)),
      );
    } else {
      barNodes.push(
        svgEl("rect", {
          x: x.toFixed(1),
          y: padTop,
          width: barW.toFixed(1),
          height: plotH,
          fill: "transparent",
        }, svgEl("title", {}, tooltip)),
      );
    }

    if (index % 4 === 0 || index === items.length - 1) {
      xLabelNodes.push(
        svgEl("text", {
          x: centerX.toFixed(1),
          y: height - 8,
          "text-anchor": "middle",
          fill: "var(--text-3)",
          "font-family": "var(--font-mono)",
          "font-size": "11",
        }, hourLabel(item.hour)),
      );
    }
  });

  return svgEl(
    "svg",
    {
      class: "chart-svg",
      viewBox: `0 0 ${width} ${height}`,
      role: "img",
      "aria-label": `${seriesLabel} for the last 24 hours`,
    },
    gridNodes,
    barNodes,
    xLabelNodes,
  );
}

/**
 * The "Hourly activity" card with its series toggle.
 * @returns {{ node: HTMLElement, update: (items: object[]) => void, showError: (message: string) => void }}
 */
export function hourlyCard() {
  const total = el("span", { class: "mono small muted" });
  const body = el("div", { class: "chart-wrap" }, loadingState());
  const choices = [["requests", "Requests"], ["tokens_out", "Output tokens"]];
  const buttons = choices.map(([metric, label]) => {
    const button = el("button", { type: "button", class: "seg-btn", "aria-pressed": "false" }, label);
    button.addEventListener("click", () => {
      selectedMetric = metric;
      draw();
    });
    return [metric, button];
  });
  let items = [];

  function draw() {
    for (const [metric, button] of buttons) {
      button.setAttribute("aria-pressed", selectedMetric === metric ? "true" : "false");
    }
    const field = selectedMetric === "tokens_out" ? "tokens_out" : "requests";
    const sum = items.reduce((acc, item) => acc + Number(item[field] || 0), 0);
    total.textContent = `${count(sum)} ${selectedMetric === "tokens_out" ? "output tokens" : "requests"}`;
    body.replaceChildren(buildHourlySvg(items, selectedMetric));
  }

  const node = card({
    title: "Hourly activity (24h)",
    actions: [
      total,
      el("div", { class: "seg-group", role: "group", "aria-label": "Chart series" }, buttons.map(([, b]) => b)),
    ],
    body,
    flush: true,
    ariaLabel: "Hourly activity",
  });
  return {
    node,
    update(next) { items = next; draw(); },
    showError(message) { body.replaceChildren(errorState(`Hourly activity is unavailable: ${message}`)); },
  };
}
