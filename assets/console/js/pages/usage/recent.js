// Usage: the recent-requests table.

import { dot, statusTone } from "../../components/badge.js";
import { dataTable } from "../../components/list.js";
import { emptyState } from "../../components/states.js";
import { el } from "../../core/dom.js";
import { durationLabel, throughputLabel, timeLabel, tokenPair } from "../../core/format.js";

function executionHref(id) {
  return `#/executions/${encodeURIComponent(id)}`;
}

function rowDuration(row) {
  if (row.status === "in_progress" && row.received_at) {
    const started = Date.parse(row.received_at);
    if (Number.isFinite(started)) return durationLabel(Date.now() - started);
  }
  return durationLabel(row.duration_ms);
}

/** Rows open the execution on click, unless the click was on a link or finished a text selection. */
function makeClickable(table, hrefs) {
  const rows = table.querySelectorAll("tbody tr");
  rows.forEach((tr, index) => {
    tr.classList.add("clickable-row");
    tr.addEventListener("click", (event) => {
      if (event.target instanceof Element && event.target.closest("a")) return;
      const selection = window.getSelection && window.getSelection();
      if (selection && String(selection)) return;
      location.hash = hrefs[index];
    });
  });
}

export function recentTable(items) {
  if (!items || items.length === 0) return emptyState("No requests yet.");
  const hrefs = items.map((row) => executionHref(row.id));
  const table = dataTable(
    [{ label: "Time" }, { label: "Source" }, { label: "Alias" }, { label: "Status" },
      { label: "Tokens", num: true }, { label: "Duration", num: true }, { label: "tok/s", num: true }],
    items.map((row, index) => [
      el("a", { class: "table-link mono small", href: hrefs[index], title: row.received_at || "" },
        timeLabel(row.received_at)),
      row.source ? el("span", { class: "chip" }, row.source) : el("span", { class: "muted" }, "—"),
      el("span", { class: "item-name" }, row.model || ""),
      el("span", { class: "row-status small" }, dot(statusTone(row.status)), row.status || "—"),
      el("span", { class: "mono small" }, tokenPair(row.tokens_in, row.tokens_out, row.tokens_source)),
      el("span", { class: "mono small" }, rowDuration(row)),
      el("span", { class: "mono small" }, throughputLabel(row)),
    ]));
  makeClickable(table, hrefs);
  return table;
}
