// Status marks: the coloured dot, the chip that pairs it with words, and the one mapping from request status to tone.

import { el } from "../core/dom.js";

/** A small coloured dot. `tone` is one of positive, warning, negative, ring-positive, ring-warning (or empty for neutral). */
export function dot(tone) {
  return el("span", { class: `dot ${tone || ""}`, "aria-hidden": "true" });
}

/** `{ tone, label, detail? }` as a pill: dot, label, and an optional muted detail. Returns null for no badge. */
export function statusChip(badge) {
  if (!badge) return null;
  const tone = badge.tone ? ` is-${badge.tone}` : "";
  return el("span", { class: `state-chip mono small${tone}${badge.detail ? " has-detail" : ""}`, title: badge.detail },
    dot(badge.tone), badge.label,
    badge.detail ? el("span", { class: "muted" }, `· ${badge.detail}`) : null);
}

/** Small inline mark for a turn that ran through the delegation MCP. */
export function delegatedChip(title) {
  return el("span", { class: "chip chip-delegated", title }, "Delegated");
}

/** Small inline mark for a turn started automatically when a background agent finished. */
export function autoChip(title) {
  return el("span", { class: "chip chip-auto", title }, "Auto");
}

/** True when a recorded turn ran as a subagent (delegation MCP). */
export function isDelegatedTurn(row) {
  const meta = row?.metadata || {};
  return meta.is_subagent === true || meta.is_subagent === "true" || meta.agent_origin === "subagent";
}

/** True when a recorded turn was started automatically (wake). */
export function isWakeTurn(row) {
  const meta = row?.metadata || {};
  return meta.turn_origin === "wake" || row?.turn_origin === "wake";
}

/** Dot tone for a request / turn status. */
export function statusTone(status) {
  if (status === "succeeded" || status === "completed") return "positive";
  if (status === "failed" || status === "error") return "negative";
  if (status === "in_progress" || status === "running") return "ring-positive";
  return "";
}
