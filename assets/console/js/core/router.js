// Hash router and render loop. Every navigation reloads the shared data, redraws the frame, and renders one page.
// UI concerns (sidebar, side peek) are passed in by main.js, so core imports nothing from components or pages.

/**
 * `#/aliases/<name>?k=v` → `{ page: "aliases", rest: ["<name>"], query: URLSearchParams }`.
 * Pages not in `pageKeys` fall back to `fallback`.
 */
export function parseHash(hash, pageKeys, fallback = "dashboard") {
  const raw = String(hash || "").replace(/^#\/?/, "");
  const qIndex = raw.indexOf("?");
  const pathPart = qIndex >= 0 ? raw.slice(0, qIndex) : raw;
  const queryPart = qIndex >= 0 ? raw.slice(qIndex + 1) : "";
  const parts = pathPart.split("/").filter(Boolean);
  const decoded = parts.map((part) => {
    try {
      return decodeURIComponent(part);
    } catch (cause) {
      return part;
    }
  });
  const page = pageKeys.has(decoded[0]) ? decoded[0] : fallback;
  return { page, rest: decoded.slice(1), query: new URLSearchParams(queryPart) };
}

/**
 * @param {object} options
 * @param {Record<string, (main: HTMLElement, context: object) => Promise<Function|void>|Function|void>} options.pages
 *   page renderers; a returned function is called before the next navigation (teardown)
 * @param {string} [options.fallback] page for an empty or unknown hash
 * @param {() => Promise<object>} options.load shared data for the frame (config, session); called on every navigation
 * @param {(args: { page: string, data: object }) => { main: HTMLElement, context: object } | null} options.frame
 *   draws the shell and returns the page container plus context for the page, or null when nothing more can render
 * @param {object} [options.hooks] lifecycle callbacks:
 *   `navigate({ page, pageChanged })` before loading, `beforePage()` right before rendering,
 *   `afterPage(main)` once the page rendered, `missingPage()` when there is no renderer
 */
export function createRouter({ pages, fallback = "dashboard", load, frame, hooks = {} }) {
  const pageKeys = new Set(Object.keys(pages));
  let generation = 0;
  let cleanupPage = null;
  let currentPage = null;

  function runCleanup() {
    if (!cleanupPage) return;
    const fn = cleanupPage;
    cleanupPage = null;
    try {
      fn();
    } catch (error) {
      // Ignore teardown errors during navigation.
    }
  }

  async function render({ notice } = {}) {
    const run = ++generation;
    runCleanup();
    const { page, rest, query } = parseHash(location.hash, pageKeys, fallback);
    hooks.navigate?.({ page, pageChanged: Boolean(currentPage && currentPage !== page) });
    currentPage = page;
    const data = await load();
    // A newer navigation started while this one was loading: let that one draw.
    if (run !== generation) return;

    const drawn = frame({ page, data });
    if (!drawn) return;
    const { main, context } = drawn;
    hooks.beforePage?.();
    const renderPage = pages[page];
    if (!renderPage) {
      hooks.missingPage?.();
      return;
    }
    const teardown = await renderPage(main, { ...context, rest, query, notice, refresh: render });
    if (run !== generation || !main.isConnected) {
      if (typeof teardown === "function") teardown();
      return;
    }
    if (typeof teardown === "function") cleanupPage = teardown;
    hooks.afterPage?.(main);
  }

  return {
    render,
    /** Listen for hash changes, default to the fallback page, and draw the first page. */
    start() {
      window.addEventListener("hashchange", () => { render(); });
      if (!location.hash) history.replaceState(null, "", `#/${fallback}`);
      return render();
    },
  };
}
