// Usage: the recent-requests table.

import { autoChip, delegatedChip, dot, isDelegatedTurn, isWakeTurn, statusTone } from "../../components/badge.js";
import { dataTable } from "../../components/list.js";
import { emptyState } from "../../components/states.js";
import { encodeSegment } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { durationLabel, timeLabel, tokenPair } from "../../core/format.js";

import { generationRateDisplay } from "../../core/turn-metrics-model.js";

function throughputCell(row) {
  const display = generationRateDisplay(row);
  return el("span", { class: "mono small", title: display?.title }, display?.text ?? "—");
}

function executionHref(id) {
  return `#/executions/${encodeSegment(id)}`;
}

function rowDuration(row) {
  if (row.status === "in_progress" && row.received_at) {
    const started = Date.parse(row.received_at);
    if (Number.isFinite(started)) return durationLabel(Date.now() - started);
  }
  return durationLabel(row.duration_ms);
}

export function recentTable(items) {
  if (!items || items.length === 0) return emptyState("No requests yet.");
  const hrefs = items.map((row) => executionHref(row.id));
  return dataTable(
    [{ label: "Time" }, { label: "Source" }, { label: "Alias" }, { label: "Status" },
      { label: "Tokens", num: true }, { label: "Duration", num: true }, { label: "tok/s", num: true }],
    items.map((row, index) => [
      el("a", { class: "table-link mono small", href: hrefs[index], title: row.received_at || "" },
        timeLabel(row.received_at)),
      row.source ? el("span", { class: "chip" }, row.source) : el("span", { class: "muted" }, "—"),
      el("span", { class: "row-title-line" },
        el("span", { class: "item-name" }, row.model || ""),
        isDelegatedTurn(row) ? delegatedChip() : null,
        isWakeTurn(row) ? autoChip() : null),
      el("span", { class: "row-status small" }, dot(statusTone(row.status)), row.status || "—"),
      el("span", { class: "mono small" }, tokenPair(row.tokens_in, row.tokens_out, row.tokens_source)),
      el("span", { class: "mono small" }, rowDuration(row)),
      throughputCell(row),
    ]),
    { rowHref: (index) => hrefs[index] });
}
