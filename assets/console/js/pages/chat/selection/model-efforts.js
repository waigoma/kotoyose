// モデルごとに最後に使った effort を覚える (localStorage)。DOM には依存しない。

const STORAGE_KEY = "kotoyose.chat.modelEfforts";
const LIMIT = 50;

/** The stored map, or null when nothing (usable) is stored. */
function read(storage) {
  try {
    const saved = JSON.parse(storage?.getItem(STORAGE_KEY) ?? "null");
    return saved && typeof saved === "object" && !Array.isArray(saved) ? saved : null;
  } catch {
    return null;
  }
}

/**
 * The effort last used with each model ref, newest last and at most 50. Values are only remembered; callers
 * check them against the model's current steps, so a stale value falls back to Default there.
 * @param {Storage|null|undefined} [storage] defaults to `localStorage`; without a usable one the memory lasts for the page
 * @returns {{ get(ref: string): string|null, remember(ref: string, effort: string|null): void, prune(refs: Iterable<string>): void }}
 */
export function modelEffortMemory(storage = globalThis.localStorage) {
  let saved = read(storage) ?? {};
  // Another tab may have written since: start every change from what is stored now.
  function update(change) {
    const next = { ...(read(storage) ?? saved) };
    if (!change(next)) return;
    const refs = Object.keys(next);
    for (const ref of refs.slice(0, Math.max(0, refs.length - LIMIT))) delete next[ref];
    saved = next;
    try {
      storage?.setItem(STORAGE_KEY, JSON.stringify(next));
    } catch {
      // Storage may be full or blocked; the page keeps the value for this visit.
    }
  }
  return {
    get: (ref) => typeof saved[ref] === "string" ? saved[ref] : null,
    remember(ref, effort) {
      if (!ref) return;
      update((next) => {
        if ((next[ref] ?? null) === (effort ?? null)) return false;
        delete next[ref];
        if (effort) next[ref] = effort;
        return true;
      });
    },
    /** Forget models the catalog no longer lists. */
    prune(refs) {
      const known = new Set(refs);
      update((next) => {
        const gone = Object.keys(next).filter((ref) => !known.has(ref));
        for (const ref of gone) delete next[ref];
        return gone.length > 0;
      });
    },
  };
}
