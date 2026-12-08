// Lists and tables: rows, row metadata, tag lists, and tables that stack into label/value pairs on narrow screens.

import { el } from "../core/dom.js";
import { dot as statusDot } from "./badge.js";

/**
 * A compact navigation row for a split list.
 * @param {{ title: string|Node, href: string, selected?: boolean, aside?: string|Node|null,
 *   secondary?: string|Node|null,
 *   dot?: { tone: string, label: string }|Node|null, tooltip?: string|null }} options
 * @returns {HTMLAnchorElement}
 */
export function compactRow({ title, href, selected = false, aside = null, dot = null, tooltip = null, secondary = null }) {
  const status = dot && !(dot instanceof Node)
    ? [statusDot(dot.tone), el("span", { class: "sr-only" }, dot.label)]
    : dot;
  const label = el("span", { class: "row-title", title: title instanceof Node ? title.textContent : title }, title);
  return el("a", { class: "list-row compact", href, "aria-current": selected ? "page" : null, title: tooltip },
    status, secondary == null ? label : el("span", { class: "row-main" }, label, secondary),
    aside == null ? null : el("span", { class: "compact-aside" }, aside));
}

/**
 * One row of a list (`.rows > .row`).
 * @param {object} options
 * @param {string|Node} options.title
 * @param {string|Node|null} [options.sub] secondary line under the title
 * @param {Node|Node[]|string|null} [options.meta] right-hand status / numbers
 * @param {string[]|null} [options.chips] short tags under the title
 * @param {string|null} [options.href] navigates when set (rendered as a link)
 * @param {(() => void)|null} [options.onSelect] activates on click / Enter / Space when there is no href
 * @param {boolean} [options.selected] marks the row that the open panel shows
 * @param {boolean} [options.titleMono]
 * @param {boolean} [options.inline] title and sub side by side instead of stacked (dense lists)
 * @param {string|null} [options.className] an extra class on the row, for a page's own column layout
 */
export function listRow({
  title, sub = null, meta = null, chips = null, href = null, onSelect = null, selected = false, titleMono = false,
  inline = false, className = null,
}) {
  const text = [
    el("span", { class: titleMono ? "row-title mono" : "row-title" }, title),
    sub ? el("span", { class: "row-sub" }, sub) : null,
    chips?.length ? el("span", { class: "chips" }, chips.map((chip) => el("span", { class: "chip" }, chip))) : null,
  ];
  const metaNodes = [meta].flat().filter((part) => part !== null && part !== undefined && part !== false && part !== "");
  const children = [
    inline ? text : el("span", { class: "row-main" }, text),
    metaNodes.length ? el("span", { class: "row-status" }, metaNodes) : null,
  ];
  const current = selected ? "true" : null;
  const rowClass = className ? `row ${className}` : "row";
  if (href) return el("a", { class: rowClass, href, "aria-current": current }, children);
  if (!onSelect) return el("div", { class: rowClass, "aria-current": current }, children);
  const row = el("div", { class: `${rowClass} clickable-row`, role: "button", tabindex: "0", "aria-current": current }, children);
  row.addEventListener("click", () => onSelect());
  row.addEventListener("keydown", (event) => {
    if (event.key !== "Enter" && event.key !== " ") return;
    event.preventDefault();
    onSelect();
  });
  return row;
}

/** Muted metadata parts separated by spacing, or null when every part is empty. */
export function rowMeta(...parts) {
  const values = parts.flat().filter((part) => part !== null && part !== undefined && part !== false && part !== "");
  return values.length ? el("span", { class: "row-sub" }, values.map((part) => el("span", {}, part))) : null;
}

/** A path that truncates with an ellipsis and shows in full on hover. */
export function pathText(path) {
  return path ? el("span", { class: "file-path mono", title: path }, path) : null;
}

/** Up to four name tags, then a "+N" that expands (when tags link somewhere) or lists the rest in its title. */
export function attachmentTags(names, hrefFor = null) {
  if (!names.length) return null;
  const limit = 4;
  const tag = (name) => {
    const href = hrefFor?.(name);
    return el(href ? "a" : "span", { class: "place-tag", href }, name);
  };
  const remaining = names.slice(limit);
  const count = `+${remaining.length}`;
  const more = remaining.length === 0 ? null : hrefFor
    ? el("details", { class: "attachment-overflow" },
      el("summary", { class: "place-tag", "aria-label": `Show ${remaining.length} more attachments` }, count),
      el("div", { class: "attachment-tags" }, remaining.map(tag)))
    : el("span", { class: "place-tag", title: remaining.join(", ") }, count);
  return el("div", { class: "attachment-tags" }, names.slice(0, limit).map(tag), more);
}

/**
 * Make a `<table><thead>…</thead><tbody>…</tbody></table>` responsive: on narrow screens each row becomes a block
 * and every cell is prefixed with its column heading. Returns the scroll wrapper.
 */
export function responsiveTable(table) {
  table.setAttribute("class", "table responsive-table");
  table.setAttribute("role", "table");
  const [head, body] = table.children;
  head.setAttribute("role", "rowgroup");
  body.setAttribute("role", "rowgroup");
  const header = head.children[0];
  header.setAttribute("role", "row");
  const headings = Array.from(header.children, (cell) => {
    cell.setAttribute("role", "columnheader");
    cell.setAttribute("scope", "col");
    return cell.textContent;
  });
  for (const row of body.children) {
    row.setAttribute("role", "row");
    Array.from(row.children).forEach((cell, i) => {
      cell.setAttribute("role", "cell");
      const label = el("span", { class: "table-cell-label", "aria-hidden": "true" }, headings[i]);
      const content = el("div", { class: "table-cell-content" }, Array.from(cell.childNodes || cell.children));
      cell.replaceChildren(label, content);
    });
  }
  return el("div", { class: "table-scroll" }, table);
}

/**
 * A responsive table from column definitions and row cells.
 * @param {{ label: string, num?: boolean, className?: string }[]} columns
 * @param {Array<Array<string|Node|null>>} rows
 * @param {object} [options]
 * @param {((index: number) => string|null)|null} [options.rowHref] makes row `index` open this hash on click; clicks on
 *   links, buttons and form controls, and clicks that end a text selection, are left alone (keyboard users follow the
 *   link inside the row)
 */
export function dataTable(columns, rows, { rowHref = null } = {}) {
  const cellClass = (column) => [column.num ? "num" : "", column.className || ""].filter(Boolean).join(" ") || null;
  const bodyRows = rows.map((cells, index) => {
    const tr = el("tr", {}, cells.map((cell, column) => el("td", { class: cellClass(columns[column] || {}) }, cell)));
    const href = rowHref?.(index);
    if (href) clickableRow(tr, href);
    return tr;
  });
  return responsiveTable(el("table", {},
    el("thead", {}, el("tr", {}, columns.map((column) => el("th", { class: cellClass(column) }, column.label)))),
    el("tbody", {}, bodyRows)));
}

function clickableRow(tr, href) {
  tr.classList.add("clickable-row");
  tr.addEventListener("click", (event) => {
    if (event.target?.closest?.("a, button, input, select, textarea, label, summary")) return;
    const selection = typeof window !== "undefined" && window.getSelection ? window.getSelection() : null;
    if (selection && String(selection)) return;
    location.hash = href;
  });
}

/**
 * The search bar above a list: a search input and an optional checkbox toggle (`.list-filter`).
 * @param {object} options
 * @param {string} [options.query] initial search text
 * @param {string} options.label accessible name of the search input
 * @param {string} [options.placeholder]
 * @param {(query: string) => unknown} options.onSearch called `debounceMs` after typing stops, or at once on Enter
 * @param {number} [options.debounceMs]
 * @param {{ label: string, checked?: boolean, onChange: (checked: boolean) => unknown }|null} [options.toggle] the box
 *   is disabled until a returned promise settles
 * @returns {HTMLElement}
 */
export function listFilter({ query = "", label, placeholder = "", onSearch, debounceMs = 200, toggle = null }) {
  const search = el("input", { class: "input", type: "search", value: query, placeholder, "aria-label": label });
  let timer = null;
  const run = () => {
    if (timer !== null) clearTimeout(timer);
    timer = null;
    onSearch(search.value);
  };
  search.addEventListener("input", () => {
    if (timer !== null) clearTimeout(timer);
    timer = setTimeout(run, debounceMs);
  });
  search.addEventListener("keydown", (event) => {
    if (event.key === "Enter") run();
  });
  let toggleNode = null;
  if (toggle) {
    const box = el("input", { type: "checkbox", checked: Boolean(toggle.checked) });
    box.addEventListener("change", async () => {
      box.disabled = true;
      try {
        await toggle.onChange(box.checked);
      } finally {
        box.disabled = false;
      }
    });
    toggleNode = el("label", { class: "list-filter-toggle small" }, box, toggle.label);
  }
  return el("div", { class: "list-filter" }, search, toggleNode);
}
