import assert from "node:assert/strict";
import { test } from "node:test";
import * as tagView from "./tag-view.js";
import { filterByTags, groupByTag, sortNames } from "./tag-view.js";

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

  // Single selected tag (case-insensitive match).
  assert.deepEqual(filterByTags(names, tagsByName, ["prod"]), ["mcp-a", "mcp-b", "mcp-c"]);

  // Multiple selected tags require ALL selected tags (AND semantics).
  assert.deepEqual(filterByTags(names, tagsByName, ["prod", "db"]), ["mcp-a", "mcp-c"]);
  assert.deepEqual(filterByTags(names, tagsByName, new Set(["DB", "internal"])), ["mcp-c"]);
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
