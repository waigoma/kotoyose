// Scroll positions that survive the router drawing a page again. Each navigation builds new nodes, so a list
// remembers where it was by key and returns there once it is back on the page.

const positions = new Map();

/**
 * Record `node`'s scroll position under `key` as it scrolls, and return a function that moves the node back to the
 * recorded position. Call that function once the node is on the page and filled, so the position is not clamped.
 * @param {HTMLElement} node
 * @param {string} key
 * @returns {() => void}
 */
export function keepScrollPosition(node, key) {
  node.addEventListener("scroll", () => { positions.set(key, node.scrollTop); });
  return () => {
    if (node.isConnected) node.scrollTop = positions.get(key) ?? 0;
  };
}

/** Forget every recorded position. */
export function forgetScrollPositions() {
  positions.clear();
}
