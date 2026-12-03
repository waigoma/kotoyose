import assert from "node:assert/strict";
import { test } from "node:test";
import * as folderModel from "./folder-model.js";
import { folderChipLabel, folderMenu } from "./folder-model.js";

test("folder_model_has_no_client_within_roots", () => {
  // B21: no client withinRoots — server decides root containment.
  assert.equal("withinRoots" in folderModel, false);
});

test("folder_menu_browse_modes_and_notes", () => {
  assert.deepEqual(
    folderMenu({ recent: ["/work/a", "/work/b"], place: { name: "host", browse: "host", roots: ["/work"] } }),
    { recent: ["/work/a", "/work/b"], canBrowse: true, note: null },
  );

  assert.deepEqual(
    folderMenu({ recent: ["C:\\work\\a"], place: { name: "win", browse: "child", roots: ["C:\\work"] } }),
    { recent: ["C:\\work\\a"], canBrowse: true, note: null },
  );

  assert.deepEqual(
    folderMenu({ recent: ["/work/a"], place: { name: "host-no-roots", browse: "none", roots: [] } }),
    { recent: ["/work/a"], canBrowse: false, note: null },
  );

  assert.deepEqual(
    folderMenu({ recent: ["C:\\work\\a"], place: { name: "old-win", browse: "child_unsupported", roots: ["C:\\work"] } }),
    { recent: ["C:\\work\\a"], canBrowse: false, note: "Update the Child to browse folders" },
  );

  assert.deepEqual(
    folderMenu({ recent: ["C:\\work\\a"], place: { name: "off-win", browse: "child_offline", roots: ["C:\\work"] } }),
    { recent: ["C:\\work\\a"], canBrowse: false, note: "Child is offline" },
  );

  // Unknown external place.browse narrows safely to non-browsable without inventing a reason.
  assert.deepEqual(
    folderMenu({ recent: ["/work/a"], place: { name: "future", browse: "future_mode", roots: [] } }),
    { recent: ["/work/a"], canBrowse: false, note: null },
  );

  assert.deepEqual(folderMenu({ recent: [], place: null }), { recent: [], canBrowse: false, note: null });
  assert.deepEqual(folderMenu(), { recent: [], canBrowse: false, note: null });
});

test("folder_menu_accepts_recent_objects_and_preserves_order", () => {
  const input = [
    { path: "/work/api", last_used_at: "2026-12-03T10:00:00Z" },
    { path: "/etc/outside", last_used_at: "2026-12-03T09:00:00Z" },
    { path: "/work/api", last_used_at: "2026-12-03T08:00:00Z" },
    { path: "" },
    null,
  ];
  const menu = folderMenu({ recent: input, place: { name: "host", browse: "host", roots: ["/work"] } });
  // B21: does not drop paths outside roots client-side; deduplicates exact repeats preserving order.
  assert.deepEqual(menu, { recent: ["/work/api", "/etc/outside"], canBrowse: true, note: null });
  assert.equal(input.length, 5);
});

test("folder chip labels handle trailing separators, Windows paths and roots", () => {
  assert.equal(folderChipLabel("/work/project/"), "project");
  assert.equal(folderChipLabel("C:\\work\\project"), "project");
  assert.equal(folderChipLabel("C:\\"), "C:\\");
  assert.equal(folderChipLabel("/"), "/");
});
