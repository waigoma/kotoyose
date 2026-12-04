// フォルダピッカー用の DOM 非依存モデル。
// B21: クライアント側の roots 判定は持たず、サーバーの browse 状態と最近のフォルダ一覧のみを扱う。

const BROWSE_POLICY = Object.freeze({
  host: Object.freeze({ canBrowse: true, note: null }),
  child: Object.freeze({ canBrowse: true, note: null }),
  none: Object.freeze({ canBrowse: false, note: null }),
  child_unsupported: Object.freeze({ canBrowse: false, note: "Update the Child to browse folders" }),
  child_offline: Object.freeze({ canBrowse: false, note: "Child is offline" }),
});

// 未知の外部 place.browse 値は UI を落とさず安全側 (参照不可・理由文言は捏造しない) に倒す。
const DEFAULT_BROWSE = Object.freeze({ canBrowse: false, note: null });

const extractPath = (entry) => {
  const raw = typeof entry === "string" ? entry : entry?.path;
  return typeof raw === "string" && raw.trim() ? raw : null;
};

/**
 * フォルダピッカーの表示状態を生成する。
 * サーバーから返る place.browse に応じて参照可否と案内文言を決定する。
 */
export function folderMenu({ recent = [], place = null } = {}) {
  const seen = new Set();
  const recentPaths = [];
  for (const entry of Array.isArray(recent) ? recent : []) {
    const path = extractPath(entry);
    if (!path || seen.has(path)) continue;
    seen.add(path);
    recentPaths.push(path);
  }
  const policy = place && typeof place.browse === "string" && Object.hasOwn(BROWSE_POLICY, place.browse)
    ? BROWSE_POLICY[place.browse]
    : DEFAULT_BROWSE;
  return { recent: recentPaths, canBrowse: policy.canBrowse, note: policy.note };
}

export function folderChipLabel(path) {
  if (/^[A-Za-z]:[\\/]+$/.test(path)) return path;
  return path.split(/[\\/]+/).filter(Boolean).at(-1) ?? path;
}

/** True when a search reads as an absolute path ("/srv", "~/work", "C:\\work", "\\\\host\\share"), so it can be used as typed. */
export function looksLikePath(text) {
  return /^(?:\/|~(?:[\\/]|$)|[A-Za-z]:[\\/]|\\\\)/.test(String(text ?? "").trim());
}

/** Shorten a long path in the middle, keeping its start and its last folders. */
export function shortenPath(path, max = 38) {
  if (path.length <= max) return path;
  const tail = Math.ceil(max * 0.6);
  return `${path.slice(0, max - tail - 1)}…${path.slice(-tail)}`;
}

export const HOST = "host";

/** The machine a place runs on: "host" or "child:<name>" (a place without one is on the Host). */
export function machineOf(place) {
  return typeof place?.on === "string" && place.on.startsWith("child:") ? place.on : HOST;
}

const childName = (machine) => machine.slice("child:".length);

/**
 * The machines the folder popup lists: this machine first, then every enrolled Child (`/admin/children`, revoked
 * ones left out) and any Child a place names that the list lacks. `online` is false only when the Child is known to
 * be away; `places` are the catalog places on that machine.
 * @returns {{ id: string, label: string, online: boolean, places: object[] }[]}
 */
export function folderMachines(places = [], children = []) {
  const machines = new Map([[HOST, { id: HOST, label: "This machine", online: true, places: [] }]]);
  for (const child of children ?? []) {
    if (!child?.name || child.revoked === true || child.status === "revoked") continue;
    const online = child.connected === true || child.status === "online";
    machines.set(`child:${child.name}`, { id: `child:${child.name}`, label: child.name, online, places: [] });
  }
  for (const place of places ?? []) {
    const id = machineOf(place);
    if (!machines.has(id)) {
      machines.set(id, { id, label: childName(id), online: place.browse !== "child_offline", places: [] });
    }
    machines.get(id).places.push(place);
  }
  return [...machines.values()];
}

// Paths are compared as written: separators unified, a trailing one dropped, drive letters case-folded.
function comparable(path) {
  const unified = String(path ?? "").trim().replace(/\\/g, "/").replace(/\/+$/, "") || "/";
  return /^[A-Za-z]:/.test(unified) ? unified.toLowerCase() : unified;
}

/**
 * The place on `machine` whose roots hold `path` (the deepest root wins), or null. This only decides whether the
 * popup offers to add a place; the server still checks the folder against the place when the session uses it.
 */
export function placeForFolder(places = [], machine, path) {
  const target = comparable(path);
  let best = null;
  let depth = -1;
  for (const place of places ?? []) {
    if (machineOf(place) !== machine) continue;
    for (const root of place.roots ?? []) {
      const base = comparable(root);
      const inside = target === base || target.startsWith(base === "/" ? "/" : `${base}/`);
      if (inside && base.length > depth) {
        best = place;
        depth = base.length;
      }
    }
  }
  return best;
}

/**
 * A place name for a folder: its last segment as a slug the server accepts (letters, digits, "-", "_", "."), made
 * unique among `taken` with "-2", "-3", …
 */
export function placeNameFor(path, taken = []) {
  const last = folderChipLabel(String(path ?? "").trim()).replace(/[:\\/]+$/, "");
  const slug = last.normalize("NFKD").replace(/[̀-ͯ]/g, "").toLowerCase()
    .replace(/[^a-z0-9._-]+/g, "-").replace(/\.{2,}/g, ".").replace(/^[-.]+|[-.]+$/g, "") || "folder";
  const names = new Set(taken);
  if (!names.has(slug)) return slug;
  for (let n = 2; ; n += 1) if (!names.has(`${slug}-${n}`)) return `${slug}-${n}`;
}

/**
 * The muted line beside a recent folder: where it sits under its place's root ("src/app", or the place's name for the
 * root itself), else the path shortened.
 */
export function folderDetail(place, path) {
  const target = comparable(path);
  const roots = (place?.roots?.length ? place.roots : [place?.cwd]).filter(Boolean)
    .map((root) => ({ root, base: comparable(root) }))
    .sort((a, b) => b.base.length - a.base.length);
  for (const { base } of roots) {
    if (target === base) return place.name;
    const prefix = base === "/" ? "/" : `${base}/`;
    if (target.startsWith(prefix)) {
      // The tail as written, without the parts the root already says.
      const written = String(path).trim().replace(/\\/g, "/").replace(/\/+$/, "");
      return written.slice(written.length - (target.length - prefix.length));
    }
  }
  return shortenPath(String(path ?? ""), 32);
}
