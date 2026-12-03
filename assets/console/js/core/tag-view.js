// エンティティ一覧のタグによる絞り込み・グルーピング・並び替えを行う DOM 非依存モジュール。
// B21: タグの正規化・検証規則はクライアントに複製せず、サーバーから受け取ったタグ一覧を表示・整理する。

const UNTAGGED_LABEL = "Untagged";

export const TAG_SORT_KEY = Object.freeze({ NAME: "name", TAG: "tag" });

const compareText = (a, b) => a.localeCompare(b, "en", { sensitivity: "base" }) || a.localeCompare(b);

function entityTags(tagsByName, name) {
  const raw = tagsByName && typeof tagsByName === "object" ? tagsByName[name] : null;
  if (!Array.isArray(raw)) return [];
  const out = [];
  for (const entry of raw) {
    if (typeof entry === "string" && entry.trim()) out.push(entry);
  }
  return out;
}

function primaryTag(tagsByName, name) {
  const tags = entityTags(tagsByName, name);
  if (!tags.length) return null;
  return tags.slice().sort(compareText)[0];
}

const SORT_COMPARATORS = Object.freeze({
  [TAG_SORT_KEY.NAME]: () => compareText,
  [TAG_SORT_KEY.TAG]: (tagsByName) => (a, b) => {
    const tagA = primaryTag(tagsByName, a);
    const tagB = primaryTag(tagsByName, b);
    if (tagA === null && tagB === null) return compareText(a, b);
    if (tagA === null) return 1;
    if (tagB === null) return -1;
    return compareText(tagA, tagB) || compareText(a, b);
  },
});

/** 選択されたすべてのタグを持つエンティティ名だけを元の順序で返す。 */
export function filterByTags(names = [], tagsByName = null, selected = []) {
  const list = Array.isArray(names) ? names : [];
  const required = [];
  if (selected && typeof selected[Symbol.iterator] === "function" && typeof selected !== "string") {
    for (const tag of selected) {
      if (typeof tag === "string" && tag.trim()) required.push(tag.trim().toLowerCase());
    }
  }
  if (!required.length) return list.slice();
  return list.filter((name) => {
    const present = new Set(entityTags(tagsByName, name).map((t) => t.toLowerCase()));
    return required.every((tag) => present.has(tag));
  });
}

/** エンティティ名をタグ単位でグループ化する。未タグは常に末尾の "Untagged" グループにまとめる。 */
export function groupByTag(names = [], tagsByName = null) {
  const byKey = new Map();
  const untagged = [];

  for (const name of Array.isArray(names) ? names : []) {
    const tags = entityTags(tagsByName, name);
    if (!tags.length) {
      untagged.push(name);
      continue;
    }
    const seenForEntity = new Set();
    for (const tag of tags) {
      const key = tag.toLowerCase();
      if (seenForEntity.has(key)) continue;
      seenForEntity.add(key);
      if (!byKey.has(key)) byKey.set(key, { tag, names: [] });
      byKey.get(key).names.push(name);
    }
  }

  const groups = Array.from(byKey.values()).sort((a, b) => compareText(a.tag, b.tag));
  if (untagged.length > 0) {
    groups.push({ tag: UNTAGGED_LABEL, names: untagged });
  }
  return groups;
}

/** エンティティ名一覧を "name" または "tag" キーで並び替えた新しい配列を返す。 */
export function sortNames(names = [], key = TAG_SORT_KEY.NAME, tagsByName = null) {
  if (!Object.hasOwn(SORT_COMPARATORS, key)) {
    throw new RangeError(`Unknown tag sort key: ${String(key)}`);
  }
  const list = Array.isArray(names) ? names.slice() : [];
  return list.sort(SORT_COMPARATORS[key](tagsByName));
}
