// モデルごとに最後に使った effort を覚える (localStorage)。DOM には依存しない。

const STORAGE_KEY = "kotoyose.chat.modelEfforts";

function read(storage) {
  try {
    const saved = JSON.parse(storage?.getItem(STORAGE_KEY) ?? "{}");
    return saved && typeof saved === "object" && !Array.isArray(saved) ? saved : {};
  } catch {
    return {};
  }
}

/**
 * The effort last used with each model ref. Values are only remembered; callers check them against the
 * model's current steps, so a stale value falls back to Default there.
 * @param {Storage|undefined} [storage] defaults to `localStorage`; without one the memory lasts for the page
 * @returns {{ get(ref: string): string|null, remember(ref: string, effort: string|null): void }}
 */
export function modelEffortMemory(storage = globalThis.localStorage) {
  const saved = read(storage);
  return {
    get: (ref) => typeof saved[ref] === "string" ? saved[ref] : null,
    remember(ref, effort) {
      if (!ref || (saved[ref] ?? null) === (effort ?? null)) return;
      if (effort) saved[ref] = effort;
      else delete saved[ref];
      try {
        storage?.setItem(STORAGE_KEY, JSON.stringify(saved));
      } catch {
        // Storage may be full or blocked; the page keeps the value for this visit.
      }
    },
  };
}
