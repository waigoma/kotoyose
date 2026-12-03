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
