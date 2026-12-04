// モデルごとに最後に使った effort と connection を覚える (localStorage)。DOM には依存しない。

const LIMIT = 50;

/** The stored map, or null when nothing (usable) is stored. */
function read(storage, key) {
  try {
    const saved = JSON.parse(storage?.getItem(key) ?? "null");
    return saved && typeof saved === "object" && !Array.isArray(saved) ? saved : null;
  } catch {
    return null;
  }
}

/**
 * One text value per model ref under `key`, newest last and at most 50. Values are only remembered; callers
 * check them against what the model offers now, so a stale value falls back to the default there.
 * @returns {{ get(ref: string): string|null, remember(ref: string, value: string|null): void, prune(refs: Iterable<string>): void }}
 */
function perModelMemory(key, storage) {
  let saved = read(storage, key) ?? {};
  // Another tab may have written since: start every change from what is stored now.
  function update(change) {
    const next = { ...(read(storage, key) ?? saved) };
    if (!change(next)) return;
    const refs = Object.keys(next);
    for (const ref of refs.slice(0, Math.max(0, refs.length - LIMIT))) delete next[ref];
    saved = next;
    try {
      storage?.setItem(key, JSON.stringify(next));
    } catch {
      // Storage may be full or blocked; the page keeps the value for this visit.
    }
  }
  return {
    get: (ref) => typeof saved[ref] === "string" ? saved[ref] : null,
    remember(ref, value) {
      if (!ref) return;
      update((next) => {
        if ((next[ref] ?? null) === (value ?? null)) return false;
        delete next[ref];
        if (value) next[ref] = value;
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

/**
 * The effort last used with each model ref; a stale one falls back to Default.
 * @param {Storage|null|undefined} [storage] defaults to `localStorage`; without a usable one the memory lasts for the page
 */
export const modelEffortMemory = (storage = globalThis.localStorage) => perModelMemory("kotoyose.chat.modelEfforts", storage);

/**
 * The connection last chosen for each model ref; one that cannot run the model at the place falls back to the
 * server's default.
 * @param {Storage|null|undefined} [storage] defaults to `localStorage`
 */
export const modelConnectionMemory = (storage = globalThis.localStorage) => perModelMemory("kotoyose.chat.modelConnections", storage);
