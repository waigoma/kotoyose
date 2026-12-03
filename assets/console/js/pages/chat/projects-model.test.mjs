import assert from "node:assert/strict";
import { test } from "node:test";
import { groupSessions, projectSelection } from "./projects-model.js";

test("groups_partition_pinned_and_unpinned_with_independent_sorting", () => {
  const projects = [
    { name: "alpha", label: "Alpha", place: "host", folder: "/work/alpha", pinned: false, position: 0 },
    { name: "pin-second", label: "Pinned Second", place: "win", folder: "C:\\proj\\b", pinned: true, position: 2 },
    { name: "beta", label: "Beta", place: "host", folder: "/work/beta", pinned: false, position: 0 },
    { name: "pin-first", label: "Pinned First", place: "host", folder: "/work/a", pinned: true, position: 1 },
    { name: "idle", label: "", place: "host", folder: "/work/idle", pinned: false, position: 0 },
  ];
  const sessions = [
    { conversation_key: "s-alpha-old", project: "alpha", last_seen_at: "2026-12-01T10:00:00Z" },
    { conversation_key: "s-pin2", project: "pin-second", last_seen_at: "2026-12-01T08:00:00Z" },
    { conversation_key: "s-beta-new", project: "beta", last_seen_at: "2026-12-03T12:00:00Z" },
    { conversation_key: "s-none-1", project: null, last_seen_at: "2026-12-03T13:00:00Z" },
    { conversation_key: "s-orphan", project: "deleted-proj", last_seen_at: "2026-12-03T11:00:00Z" },
    { conversation_key: "s-alpha-mid", project: "alpha", last_seen_at: "2026-12-02T10:00:00Z" },
  ];

  const { pinned, unpinned } = groupSessions(sessions, projects);
  assert.deepEqual(pinned.map((g) => g.project.name), ["pin-first", "pin-second"]);
  assert.deepEqual(unpinned.map((g) => g.project?.name ?? null), ["beta", "alpha", "idle", null]);
  const groups = [...pinned, ...unpinned];
  assert.deepEqual(
    groups.map((g) => ({
      name: g.project?.name ?? null,
      title: g.title,
      subtitle: g.subtitle,
      keys: g.sessions.map((s) => s.conversation_key),
    })),
    [
      { name: "pin-first", title: "Pinned First", subtitle: "host · /work/a", keys: [] },
      { name: "pin-second", title: "Pinned Second", subtitle: "win · C:\\proj\\b", keys: ["s-pin2"] },
      { name: "beta", title: "Beta", subtitle: "host · /work/beta", keys: ["s-beta-new"] },
      { name: "alpha", title: "Alpha", subtitle: "host · /work/alpha", keys: ["s-alpha-old", "s-alpha-mid"] },
      { name: "idle", title: "idle", subtitle: "host · /work/idle", keys: [] },
      { name: null, title: "No project", subtitle: null, keys: ["s-none-1", "s-orphan"] },
    ],
  );
  // Group keeps reference to original project object.
  assert.equal(groups[0].project.name, "pin-first");
  assert.equal(groups[5].project, null);
});

test("groupSessions omits No project when all sessions belong to projects", () => {
  const projects = [{ name: "web", label: "Web", place: "host", folder: "/work/web", pinned: false, position: 0 }];
  const sessions = [{ conversation_key: "s1", project: "web", last_seen_at: "2026-12-03T10:00:00Z" }];
  const { unpinned: groups } = groupSessions(sessions, projects);
  assert.equal(groups.length, 1);
  assert.equal(groups[0].title, "Web");
  assert.equal(groups[0].subtitle, "host · /work/web");
});

test("projectSelection returns Partial<Selection> from project defaults", () => {
  assert.deepEqual(
    projectSelection({
      name: "web",
      label: "Web",
      place: "win",
      folder: "C:\\proj\\web",
      model: "claude/sol",
      effort: "high",
      toolset: "coding",
      approval: "ask-all",
      pinned: true,
      position: 0,
    }),
    {
      mode: "compose",
      alias: null,
      project: "web",
      place: "win",
      folder: "C:\\proj\\web",
      model: "claude/sol",
      effort: "high",
      toolset: "coding",
      approval: "ask-all",
    },
  );

  // Project without optional defaults does not clobber model/toolset/approval.
  assert.deepEqual(
    projectSelection({
      name: "docs",
      label: "Docs",
      place: "host",
      folder: "/work/docs",
      model: null,
      toolset: null,
      approval: null,
    }),
    {
      project: "docs",
      place: "host",
      folder: "/work/docs",
    },
  );

  assert.deepEqual(projectSelection(null), {});
});
