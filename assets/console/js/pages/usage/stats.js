// Usage overview: the 24h / 7d stat cards.

import { card } from "../../components/card.js";
import { errorState } from "../../components/states.js";
import { el } from "../../core/dom.js";
import { count, durationLabel } from "../../core/format.js";

function statCard(label, value, secondary) {
  return card({
    className: "stat-card",
    flush: true,
    body: [
      el("span", { class: "stat-label" }, label),
      el("span", { class: "stat-value" }, value),
      secondary ? el("span", { class: "stat-sub" }, secondary) : null,
    ],
  });
}

function avgDuration(bucket) {
  if (!bucket || !bucket.total_requests) return "—";
  return durationLabel(bucket.avg_duration_ms);
}

/** The four stat cards for `/admin/stats` (zeros while it is loading). */
export function statCards(stats) {
  const p24 = (stats && stats.past_24h) || {};
  const p7 = (stats && stats.past_7d) || {};
  return [
    statCard("Requests (24h)", count(p24.total_requests ?? 0), `7d: ${count(p7.total_requests ?? 0)}`),
    statCard(
      "Success / failure (24h)",
      `${count(p24.successful ?? 0)} / ${count(p24.failed ?? 0)}`,
      `7d: ${count(p7.successful ?? 0)} / ${count(p7.failed ?? 0)}`,
    ),
    statCard(
      "Tokens in → out (24h)",
      `${count(p24.total_tokens_in ?? 0)} → ${count(p24.total_tokens_out ?? 0)}`,
      `7d: ${count(p7.total_tokens_in ?? 0)} → ${count(p7.total_tokens_out ?? 0)}`,
    ),
    statCard("Average duration (24h)", avgDuration(p24), p7.total_requests ? `7d: ${avgDuration(p7)}` : null),
  ];
}

/** Replaces the stat cards with one error card spanning the grid. */
export function statsError(message) {
  return card({ className: "wide-stat", flush: true, body: errorState(`Stats are unavailable: ${message}`) });
}
