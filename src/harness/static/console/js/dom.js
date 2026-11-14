// DOM helpers. Strings always enter as text nodes, so no innerHTML is used anywhere in the console.

/**
 * Create an element. `props` takes attributes, `class`, `on*` listeners and boolean flags.
 * `children` may be nodes, strings, numbers, arrays, or null/false (skipped).
 */
export function el(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(props || {})) {
    if (value === undefined || value === null || value === false) continue;
    if (key === "class") node.className = value;
    else if (key.startsWith("on") && typeof value === "function") {
      node.addEventListener(key.slice(2), value);
    } else if (value === true) node.setAttribute(key, "");
    else node.setAttribute(key, String(value));
  }
  append(node, children);
  return node;
}

/** Append children (nodes, strings, numbers, nested arrays). null / false / undefined are skipped. */
export function append(node, children) {
  for (const child of children.flat(Infinity)) {
    if (child === undefined || child === null || child === false) continue;
    node.append(child instanceof Node ? child : document.createTextNode(String(child)));
  }
  return node;
}

/** A small colored dot. `tone` is one of positive, warning, negative, ring-positive, ring-warning. */
export function dot(tone) {
  return el("span", { class: `dot ${tone || ""}`, "aria-hidden": "true" });
}

/** An inline error line, or nothing. */
export function errorLine(message) {
  return el("p", { class: "error", role: "alert" }, message || null);
}

const SVG_NS = "http://www.w3.org/2000/svg";

/** Create an SVG element with attributes (no innerHTML). */
export function svgEl(tag, props = {}, ...children) {
  const node = document.createElementNS(SVG_NS, tag);
  for (const [key, value] of Object.entries(props || {})) {
    if (value === undefined || value === null || value === false) continue;
    node.setAttribute(key, String(value));
  }
  append(node, children);
  return node;
}
