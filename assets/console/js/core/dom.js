// DOM primitives. Strings always enter as text nodes, so no innerHTML is used anywhere in the console.
// View helpers built on these live in js/components/.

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

/**
 * Replace the contents of `container` without losing keyboard focus: the link, button, or summary
 * that had it is matched again by its target, class, and provider section.
 */
export function preservingFocus(container, replace) {
  const focusables = () => ["a", "button", "summary"].flatMap((tag) =>
    Array.from(container.querySelectorAll(tag), (node) => {
      let provider = "";
      for (let parent = node; parent && parent !== container && !provider; parent = parent.parentNode) {
        provider = parent.getAttribute?.("data-provider") || "";
      }
      return { node, key: JSON.stringify([tag, node.getAttribute("href"), node.className, provider]) };
    }));
  const before = focusables();
  const focused = before.find((item) => item.node === document.activeElement);
  const position = before.filter((item) => item.key === focused?.key).indexOf(focused);
  replace();
  if (!focused) return;
  const matches = focusables().filter((item) => item.key === focused.key);
  matches[position]?.node.focus({ preventScroll: true });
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
