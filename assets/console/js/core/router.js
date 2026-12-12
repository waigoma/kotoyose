// Hash router and render loop. Every navigation reloads the shared data, redraws the frame, and renders one page;
// a move within the shown page goes to that page's `select` instead, which keeps the frame and the page.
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
 * @param {Record<string, (main: HTMLElement, context: object) => Promise<Function|object|void>|Function|object|void>} options.pages
 *   page renderers. A returned function is called before the next navigation (teardown). A returned object with
 *   `select(context)` handles the next navigation to the same page (another entry, another query) without drawing
 *   the page again: it resolves true when it did, or false to have the page drawn again
 * @param {Record<string, string>} [options.redirects] legacy page keys and their replacement paths
 * @param {(route: object) => string | undefined} [options.canonicalHash] replacement hash for a parsed route
 * @param {string} [options.fallback] page for an empty or unknown hash
 * @param {() => Promise<object>} options.load shared data for the frame (config, session); called on every navigation
 * @param {(args: { page: string, rest: string[], data: object }) => { main: HTMLElement, context: object } | null} options.frame
 *   draws the shell and returns the page container plus context for the page, or null when nothing more can render.
 * @param {(args: { page: string, rest: string[], data: object }) => object | null} [options.reuseFrame]
 *   the page context for a navigation that the shown page's `select` handles, keeping the drawn frame; null draws
 *   the frame again
 * @param {object} [options.hooks] lifecycle callbacks:
 *   `beforeNavigate({ from, to })` before a hash change is followed (a click on an in-app link, Back / Forward, a
 *   typed address): return true to go on, false to stay, or a promise of either (the address shows `from` while it
 *   is pending, and `to` is followed once it resolves true; the latest target wins when asked again meanwhile),
 *   `navigate({ page, rest, pageChanged })` before loading, `beforePage()` right before rendering,
 *   `afterPage(main)` once the page rendered, `missingPage()` when there is no renderer
 */
export function createRouter({
  pages, fallback = "dashboard", load, frame, reuseFrame, hooks = {}, redirects = {}, canonicalHash,
}) {
  const pageKeys = new Set(Object.keys(pages));
  let generation = 0;
  let cleanupPage = null;
  let currentPage = null;
  let shownView = null; // the shown page's `select`, with the container it drew into
  let shownHash = null; // the hash of the latest render; a blocked navigation puts it back
  let allowedHash = null; // a hash the guard already agreed to (followed after the question)
  let asking = null;
  let askedTarget = null;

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

  /** Draw the page again, as after a save: never handed to `select`. */
  const refresh = (options = {}) => render({ ...options, full: true });

  async function render({ notice, full = false } = {}) {
    const run = ++generation;
    const match = /^#\/?([^/?]+)(.*)$/.exec(location.hash);
    const destination = match && Object.hasOwn(redirects, match[1]) && redirects[match[1]];
    const hash = destination ? `#/${destination}${match[2]}` : location.hash;
    const route = parseHash(hash, pageKeys, fallback);
    const canonical = canonicalHash?.(route) || hash;
    if (canonical !== location.hash) history.replaceState(history.state, "", canonical);
    shownHash = canonical;
    const { page, rest, query } = canonical === hash ? route : parseHash(canonical, pageKeys, fallback);
    const view = !full && currentPage === page ? shownView : null;
    if (!view) {
      shownView = null;
      runCleanup();
    }
    hooks.navigate?.({ page, rest, pageChanged: Boolean(currentPage && currentPage !== page) });
    currentPage = page;
    const data = await load();
    // A newer navigation started while this one was loading: let that one draw.
    if (run !== generation) return;
    const isCurrent = () => run === generation;

    if (view) {
      const context = reuseFrame?.({ page, rest, data });
      if (context && view.main.isConnected) {
        hooks.beforePage?.();
        const selected = await view.select({ ...context, rest, query, notice, refresh, isCurrent });
        if (run !== generation) return;
        if (selected) {
          hooks.afterPage?.(view.main);
          return;
        }
      }
      shownView = null;
      runCleanup();
    }

    const drawn = frame({ page, rest, data });
    if (!drawn) return;
    const { main, context } = drawn;
    hooks.beforePage?.();
    const renderPage = pages[page];
    if (!renderPage) {
      hooks.missingPage?.();
      return;
    }
    // A page that waits (for data or its editor) checks this before drawing: a newer navigation may have started.
    const result = await renderPage(main, { ...context, rest, query, notice, refresh, isCurrent });
    const teardown = typeof result === "function" ? result : result?.teardown;
    if (run !== generation || !main.isConnected) {
      if (typeof teardown === "function") teardown();
      return;
    }
    if (typeof teardown === "function") cleanupPage = teardown;
    if (typeof result?.select === "function") shownView = { main, select: result.select };
    hooks.afterPage?.(main);
  }

  /**
   * Ask `beforeNavigate` about going to `to`: true to go on now, false to stay, or a promise while the question is
   * open. A yes then follows the latest target itself (allowedHash + location.hash); the promise resolves afterwards.
   */
  function ask(to) {
    if (asking) {
      askedTarget = to;
      return false;
    }
    const verdict = hooks.beforeNavigate ? hooks.beforeNavigate({ from: shownHash, to }) : true;
    if (verdict === true || verdict === undefined) return true;
    if (!verdict || typeof verdict.then !== "function") return false;
    askedTarget = to;
    asking = Promise.resolve(verdict).then((proceed) => {
      asking = null;
      if (proceed && askedTarget !== location.hash) {
        allowedHash = askedTarget;
        location.hash = askedTarget;
      }
    }, () => { asking = null; });
    return asking;
  }

  /** A hash change (Back, Forward, a typed address, code): a held one shows the last rendered hash meanwhile. */
  function onHashChange() {
    const to = location.hash;
    if (to === allowedHash) {
      allowedHash = null;
      return render();
    }
    const answer = ask(to);
    if (answer === true) return render();
    restore();
    return answer || Promise.resolve();
  }

  /**
   * A click on an in-app link (`<a href="#/…">`), asked before the hash changes: a held link adds no history entry,
   * so Back still goes where it did.
   */
  function onClick(event) {
    if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const link = event.target?.closest?.("a[href]");
    const href = link?.getAttribute("href");
    if (!href || !href.startsWith("#") || link.getAttribute("target") || href === location.hash) return;
    if (ask(href) !== true) event.preventDefault();
  }

  /** Show the last rendered hash again without a new history entry (replaceState fires no hashchange). */
  function restore() {
    if (shownHash !== null && location.hash !== shownHash) history.replaceState(history.state, "", shownHash || "#");
  }

  return {
    render,
    onHashChange,
    onClick,
    /** Listen for hash changes, default to the fallback page, and draw the first page. */
    start() {
      window.addEventListener("hashchange", () => { onHashChange(); });
      document.addEventListener("click", onClick, true);
      if (!location.hash) history.replaceState(null, "", `#/${fallback}`);
      return render();
    },
  };
}
