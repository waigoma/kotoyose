// Card: `section.card > .card-head + .card-body (+ .card-foot)`.

import { el } from "../core/dom.js";

/**
 * @param {object} options
 * @param {string|null} [options.title] heading text (an h2); the head is omitted when there is no title, count or actions
 * @param {number|string|null} [options.count] shown next to the title, e.g. the number of rows
 * @param {Node|Node[]|null} [options.actions] controls on the right of the head
 * @param {Node|Node[]|string|null} [options.body]
 * @param {boolean} [options.flush] append `body` as is (lists, tables, states) instead of padding it in `.card-body`
 * @param {Node|Node[]|null} [options.footer] right-aligned row under the body
 * @param {string|null} [options.ariaLabel] accessible name when the title alone is not specific enough
 * @param {string} [options.className] extra classes on the section
 */
export function card({
  title = null, count = null, actions = null, body = null, flush = false, footer = null,
  ariaLabel = null, className = "",
} = {}) {
  const actionNodes = [actions].flat().filter(Boolean);
  const hasCount = count !== null && count !== undefined && count !== "";
  // Without actions the count sits at the far right; with actions it follows the title (see .card-actions).
  const head = title || hasCount || actionNodes.length
    ? el("div", { class: "card-head" },
      title ? el("h2", { class: "card-title" }, title) : null,
      hasCount ? el("span", { class: "mono small muted card-count" }, String(count)) : null,
      actionNodes.length ? el("div", { class: "card-actions" }, actionNodes) : null)
    : null;
  const footerNodes = [footer].flat().filter(Boolean);
  return el("section", { class: className ? `card ${className}` : "card", "aria-label": ariaLabel },
    head,
    flush ? body : el("div", { class: "card-body" }, body),
    footerNodes.length ? el("div", { class: "card-foot" }, footerNodes) : null);
}
