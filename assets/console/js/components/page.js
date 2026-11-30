// Page header: the title row every page starts with.

import { el } from "../core/dom.js";

/**
 * `header.page-head` with the title, an optional one-line purpose, and actions on the right.
 * @param {object} options
 * @param {string} options.title
 * @param {string|Node|null} [options.subtitle]
 * @param {Node|Node[]|null} [options.actions] one node, or several (grouped so they wrap together)
 */
export function pageHeader({ title, subtitle = null, actions = null }) {
  const actionNodes = [actions].flat().filter(Boolean);
  return el("header", { class: "page-head" },
    el("div", {},
      el("h1", { class: "page-title" }, title),
      subtitle ? el("p", { class: "page-sub" }, subtitle) : null),
    actionNodes.length > 1 ? el("div", { class: "page-actions" }, actionNodes) : actionNodes[0] || null);
}
