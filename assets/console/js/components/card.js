// Card: `section.card > .card-head + .card-body (+ .card-foot)`, and the stat cards built on it.

import { el } from "../core/dom.js";

const hasValue = (value) => value !== null && value !== undefined && value !== "";

/**
 * @param {object} options
 * @param {string|null} [options.title] heading text (an h2); the head is omitted when there is no title, count or actions
 * @param {number|string|null} [options.count] shown next to the title, e.g. the number of rows
 * @param {Node|Node[]|null} [options.actions] controls on the right of the head
 * @param {Node|Node[]|string|null} [options.body]
 * @param {boolean} [options.flush] append `body` as is (lists, tables, states) instead of padding it in `.card-body`
 * @param {Node|Node[]|null} [options.footer] right-aligned row under the body
 * @param {string|null} [options.ariaLabel] accessible name when the title alone is not specific enough
 * @param {string|null} [options.id] element id (an anchor target)
 * @param {string} [options.className] extra classes on the section
 * @returns {HTMLElement & { setCount: (count: number|string|null) => void }} `setCount` updates the count in place
 *   (a card created without a title has no head to show it in)
 */
export function card({
  title = null, count = null, actions = null, body = null, flush = false, footer = null,
  ariaLabel = null, id = null, className = "",
} = {}) {
  const actionNodes = [actions].flat().filter(Boolean);
  // Without actions the count sits at the far right; with actions it follows the title (see .card-actions).
  const countNode = el("span", { class: "mono small muted card-count", hidden: !hasValue(count) },
    hasValue(count) ? String(count) : null);
  const head = title || hasValue(count) || actionNodes.length
    ? el("div", { class: "card-head" },
      title ? el("h2", { class: "card-title" }, title) : null,
      countNode,
      actionNodes.length ? el("div", { class: "card-actions" }, actionNodes) : null)
    : null;
  const footerNodes = [footer].flat().filter(Boolean);
  const section = el("section", { class: className ? `card ${className}` : "card", "aria-label": ariaLabel, id },
    head,
    flush ? body : el("div", { class: "card-body" }, body),
    footerNodes.length ? el("div", { class: "card-foot" }, footerNodes) : null);
  section.setCount = (next) => {
    countNode.textContent = hasValue(next) ? String(next) : "";
    countNode.hidden = !hasValue(next);
  };
  return section;
}

/** One figure in a stat grid: a small label, the value, and an optional muted line under it. */
export function statCard({ label, value, sub = null }) {
  return card({
    className: "stat-card",
    flush: true,
    body: [
      el("span", { class: "stat-label" }, label),
      el("span", { class: "stat-value" }, value),
      sub ? el("span", { class: "stat-sub" }, sub) : null,
    ],
  });
}

/** A responsive grid (4 / 2 / 1 columns) of `statCard`s; a child with class `wide-stat` spans the whole row. */
export function statGrid(cards = []) {
  return el("div", { class: "stat-grid" }, cards);
}
