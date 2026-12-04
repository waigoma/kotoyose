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

test("folder machines: this machine first, then the Children, with each machine's places", async () => {
  const { folderMachines } = await import("./folder-model.js");
  const places = [
    { name: "lab", on: "host" }, { name: "legacy" }, { name: "win-work", on: "child:win" },
    { name: "gone", on: "child:ghost", browse: "child_offline" },
  ];
  const children = [{ name: "win", status: "online" }, { name: "mac", status: "waiting" }, { name: "old", status: "revoked", revoked: true }];
  assert.deepEqual(folderMachines(places, children).map(({ id, label, online, places: own }) => [id, label, online, own.map(({ name }) => name)]), [
    ["host", "This machine", true, ["lab", "legacy"]],
    ["child:win", "win", true, ["win-work"]],
    ["child:mac", "mac", false, []],
    ["child:ghost", "ghost", false, ["gone"]],
  ]);
  assert.deepEqual(folderMachines([], undefined).map(({ id }) => id), ["host"], "no places and no Children still list this machine");
});

test("placeForFolder: the deepest root on the same machine holds the folder", async () => {
  const { placeForFolder } = await import("./folder-model.js");
  const places = [
    { name: "home", on: "host", roots: ["/home/me"] },
    { name: "proj", on: "host", roots: ["/home/me/proj/"] },
    { name: "bare", on: "host", roots: [] },
    { name: "win", on: "child:win", roots: ["C:\\Work"] },
  ];
  assert.equal(placeForFolder(places, "host", "/home/me/proj/src")?.name, "proj");
  assert.equal(placeForFolder(places, "host", "/home/me/projects")?.name, "home", "a sibling with the same prefix is not inside");
  assert.equal(placeForFolder(places, "host", "/home/me")?.name, "home");
  assert.equal(placeForFolder(places, "host", "/srv"), null);
  assert.equal(placeForFolder(places, "child:win", "c:/work/app")?.name, "win", "drive paths compare case-folded across separators");
  assert.equal(placeForFolder(places, "child:win", "/home/me"), null, "another machine's roots never hold it");
});

test("placeNameFor: a slug of the folder's name, unique among the places", async () => {
  const { placeNameFor } = await import("./folder-model.js");
  assert.equal(placeNameFor("/home/me/My Project", []), "my-project");
  assert.equal(placeNameFor("D:\\Programming\\Café_v2.0", []), "cafe_v2.0");
  assert.equal(placeNameFor("/work/app", ["app", "app-2"]), "app-3");
  assert.equal(placeNameFor("C:\\", []), "c");
  assert.equal(placeNameFor("/", []), "folder");
  assert.equal(placeNameFor("/x/..hidden..", []), "hidden");
  assert.equal(placeNameFor("/x/日本語", []), "folder");
});

test("folderDetail: where a recent folder sits under its place's root", async () => {
  const { folderDetail } = await import("./folder-model.js");
  assert.equal(folderDetail({ name: "lab", roots: ["/home/me/lab/"] }, "/home/me/lab/src/App"), "src/App");
  assert.equal(folderDetail({ name: "lab", roots: ["/home/me/lab"] }, "/home/me/lab"), "lab", "the root itself is the place");
  assert.equal(folderDetail({ name: "w", roots: ["C:\\Work"] }, "c:\\work\\My App"), "My App");
  assert.equal(folderDetail({ name: "w", cwd: "/x" }, "/x/y"), "y", "a place without roots counts from its cwd");
  assert.equal(folderDetail({ name: "w", roots: ["/x"] }, "/a/very/long/path/that/no/root/of/this/place/holds"), "/a/very/lon…/of/this/place/holds");
});
