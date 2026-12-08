// DOM-independent entity name search, tag colours, filtering, grouping, and sorting.
// B21/B22: タグの正規化・大文字小文字畳み込みはクライアントで行わず、サーバーから受け取った文字列のまま比較・整理する。

const UNTAGGED_LABEL = "Untagged";
export { UNTAGGED_LABEL as UNTAGGED };

/** Return the stable palette pair for a tag, using grey for the untagged group. */
export function tagColor(tag) {
  let slot = "none";
  if (tag !== UNTAGGED_LABEL && tag !== "untagged") {
    let sum = 0;
    for (let i = 0; i < tag.length; i += 1) sum += tag.charCodeAt(i);
    slot = (sum * 31) % 6 + 1;
  }
  return { bg: `var(--tag-${slot}-bg)`, fg: `var(--tag-${slot}-fg)` };
}

/** Filter names in their original order by a case-insensitive substring of their searchable text. */
export function searchNames(names, query, searchText = (name) => name) {
  const needle = query.toLowerCase();
  return names.filter((name) => searchText(name).toLowerCase().includes(needle));
}

export const TAG_SORT_KEY = Object.freeze({ NAME: "name", TAG: "tag" });

const compareText = (a, b) => a.localeCompare(b, "en", { sensitivity: "base" }) || a.localeCompare(b);

function entityTags(tagsByName, name) {
  const raw = tagsByName && typeof tagsByName === "object" && Object.hasOwn(tagsByName, name) ? tagsByName[name] : null;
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

/** コレクション内の重複しないタグを名前順で返す（フィルタのチップ用）。 */
export function distinctTags(tagsByName = null) {
  const seen = new Set();
  for (const name of Object.keys(tagsByName && typeof tagsByName === "object" ? tagsByName : {})) {
    for (const tag of entityTags(tagsByName, name)) seen.add(tag);
  }
  return [...seen].sort(compareText);
}

/** 選択されたすべてのタグを持つエンティティ名だけを元の順序で返す。 */
export function filterByTags(names = [], tagsByName = null, selected = []) {
  const list = Array.isArray(names) ? names : [];
  const required = [];
  if (selected && typeof selected[Symbol.iterator] === "function" && typeof selected !== "string") {
    for (const tag of selected) {
      if (typeof tag === "string" && tag.trim()) required.push(tag);
    }
  }
  if (!required.length) return list.slice();
  return list.filter((name) => {
    const present = new Set(entityTags(tagsByName, name));
    return required.every((tag) => present.has(tag));
  });
}

/** エンティティ名をタグ単位でグループ化する。未タグは常に末尾の "Untagged" グループにまとめる。 */
export function groupByTag(names = [], tagsByName = null) {
  const byTag = new Map();
  const untagged = [];

  for (const name of Array.isArray(names) ? names : []) {
    const tags = entityTags(tagsByName, name);
    if (!tags.length) {
      untagged.push(name);
      continue;
    }
    const seenForEntity = new Set();
    for (const tag of tags) {
      if (seenForEntity.has(tag)) continue;
      seenForEntity.add(tag);
      if (!byTag.has(tag)) byTag.set(tag, []);
      byTag.get(tag).push(name);
    }
  }

  const groups = Array.from(byTag.entries())
    .sort(([a], [b]) => compareText(a, b))
    .map(([tag, groupNames]) => ({ tag, names: groupNames }));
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
