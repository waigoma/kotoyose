// Usage overview: the 24h / 7d stat cards.

import { card, statCard } from "../../components/card.js";
import { errorState } from "../../components/states.js";
import { count, durationLabel } from "../../core/format.js";

function avgDuration(bucket) {
  if (!bucket || !bucket.total_requests) return "—";
  return durationLabel(bucket.avg_duration_ms);
}

/** The four stat cards for `/admin/stats` (zeros while it is loading). */
export function statCards(stats) {
  const p24 = (stats && stats.past_24h) || {};
  const p7 = (stats && stats.past_7d) || {};
  return [
    statCard({ label: "Requests (24h)", value: count(p24.total_requests ?? 0), sub: `7d: ${count(p7.total_requests ?? 0)}` }),
    statCard({
      label: "Success / failure (24h)",
      value: `${count(p24.successful ?? 0)} / ${count(p24.failed ?? 0)}`,
      sub: `7d: ${count(p7.successful ?? 0)} / ${count(p7.failed ?? 0)}`,
    }),
    statCard({
      label: "Tokens in → out (24h)",
      value: `${count(p24.total_tokens_in ?? 0)} → ${count(p24.total_tokens_out ?? 0)}`,
      sub: `7d: ${count(p7.total_tokens_in ?? 0)} → ${count(p7.total_tokens_out ?? 0)}`,
    }),
    statCard({ label: "Average duration (24h)", value: avgDuration(p24), sub: p7.total_requests ? `7d: ${avgDuration(p7)}` : null }),
  ];
}

/** Replaces the stat cards with one error card spanning the grid. */
export function statsError(message) {
  return card({ className: "wide-stat", flush: true, body: errorState(`Stats are unavailable: ${message}`) });
}
