import assert from "node:assert/strict";
import { test } from "node:test";
import * as tagView from "./tag-view.js";
import { distinctTags, filterByTags, groupByTag, sortNames } from "./tag-view.js";

test("tag_view_has_no_client_normalize_tags", () => {
  // B21: no client normalizeTags — server validates and normalizes tags.
  assert.equal("normalizeTags" in tagView, false);
});

test("filter_requires_all_selected", () => {
  const names = ["mcp-a", "mcp-b", "mcp-c", "mcp-d"];
  const tagsByName = {
    "mcp-a": ["Prod", "db"],
    "mcp-b": ["prod"],
    "mcp-c": ["db", "prod", "internal"],
    "mcp-d": [],
  };

  // Empty selection keeps all items in original order without mutating input.
  const all = filterByTags(names, tagsByName, []);
  assert.deepEqual(all, ["mcp-a", "mcp-b", "mcp-c", "mcp-d"]);
  assert.notEqual(all, names);

  // B22: exact tag matching as returned by the server (no client-side case folding).
  assert.deepEqual(filterByTags(names, tagsByName, ["prod"]), ["mcp-b", "mcp-c"]);
  assert.deepEqual(filterByTags(names, tagsByName, ["Prod"]), ["mcp-a"]);

  // Multiple selected tags require ALL selected tags (AND semantics), case-sensitive.
  assert.deepEqual(filterByTags(names, tagsByName, ["prod", "db"]), ["mcp-c"]);
  assert.deepEqual(filterByTags(names, tagsByName, ["Prod", "db"]), ["mcp-a"]);
  assert.deepEqual(filterByTags(names, tagsByName, new Set(["DB", "internal"])), []);
  assert.deepEqual(filterByTags(names, tagsByName, new Set(["db", "internal"])), ["mcp-c"]);
  assert.deepEqual(filterByTags(names, tagsByName, ["prod", "missing"]), []);
});

test("group_untagged_last", () => {
  const names = ["a", "b", "c", "d"];
  const tagsByName = {
    a: ["zebra", "alpha"],
    b: [],
    c: ["alpha"],
  };

  assert.deepEqual(groupByTag(names, tagsByName), [
    { tag: "alpha", names: ["a", "c"] },
    { tag: "zebra", names: ["a"] },
    { tag: "Untagged", names: ["b", "d"] },
  ]);

  // No empty Untagged group when every item is tagged.
  assert.deepEqual(groupByTag(["a", "c"], tagsByName), [
    { tag: "alpha", names: ["a", "c"] },
    { tag: "zebra", names: ["a"] },
  ]);

  // B22: tags are grouped verbatim without case folding; exact duplicates on one entity are deduplicated.
  const caseGroups = groupByTag(["a", "b"], { a: ["Work", "work", "Work"], b: ["work"] });
  const byTag = Object.fromEntries(caseGroups.map((g) => [g.tag, g.names]));
  assert.deepEqual(Object.keys(byTag).sort(), ["Work", "work"]);
  assert.deepEqual(byTag.Work, ["a"]);
  assert.deepEqual(byTag.work, ["a", "b"]);
});

test("sort_names_by_name_and_tag", () => {
  const names = ["zeta", "Beta", "alpha", "gamma"];
  const tagsByName = {
    zeta: ["ops", "api"],
    Beta: ["api"],
    alpha: [],
    gamma: ["dev"],
  };

  const byName = sortNames(names, "name", tagsByName);
  assert.deepEqual(byName, ["alpha", "Beta", "gamma", "zeta"]);
  // Does not mutate input array.
  assert.deepEqual(names, ["zeta", "Beta", "alpha", "gamma"]);

  // By tag: lowest tag alphabetically, tie-break by name, untagged last.
  const byTag = sortNames(names, "tag", tagsByName);
  assert.deepEqual(byTag, ["Beta", "zeta", "gamma", "alpha"]);

  // Unknown sort key is rejected rather than silently coerced.
  assert.throws(() => sortNames(names, "unknown", tagsByName), RangeError);
});

test("distinct_tags_lists_each_tag_once_in_name_order", () => {
  const tagsByName = { a: ["prod", "db"], b: ["prod"], c: [], d: ["Db"] };
  assert.deepEqual(distinctTags(tagsByName), ["db", "Db", "prod"]);
  assert.deepEqual(distinctTags(null), []);
});

test("tagColor is stable and maps untagged to grey", () => {
  const { tagColor, UNTAGGED } = tagView;
  const color = tagColor("coding");
  assert.deepEqual(color, tagColor("coding"));
  assert.match(color.bg, /^var\(--tag-[1-6]-bg\)$/);
  assert.deepEqual(color, { bg: "var(--tag-5-bg)", fg: "var(--tag-5-fg)" });
  assert.equal(UNTAGGED, "Untagged");
  assert.equal(tagColor("Untagged").bg, "var(--tag-none-bg)");
  assert.deepEqual(tagColor("untagged"), tagColor(UNTAGGED));
});

test("searchNames filters case-insensitively", () => {
  const names = ["Github", "postgres"];
  assert.deepEqual(tagView.searchNames(names, "git"), ["Github"]);
  assert.deepEqual(tagView.searchNames(names, ""), names);
});
