import assert from "node:assert/strict";
import { test } from "node:test";
import * as model from "./projects-model.js";

test("pinned moves reserve positions for their neighbors in either direction", () => {
  const projects = [0, 1, 2, 3].map((position) => ({ position }));
  const positions = (index, direction) => model.pinnedPositionChanges(projects, index, direction)
    .map(({ project, position }) => [project.position, position]);
  assert.deepEqual(positions(0, 1), [[3, 4], [2, 3], [0, 2]]);
  assert.deepEqual(positions(3, -1), [[0, -1], [1, 0], [3, 1]]);
  assert.deepEqual(positions(0, -1), []);
  assert.deepEqual(positions(2, 1), [[2, 4]]);
});

test("pinned moves with duplicate positions swap exactly one neighbor", () => {
  const projects = ["a", "b", "c"].map((name) => ({ name, position: 0 }));
  for (const [index, direction, expected] of [[0, 1, "bac"], [2, -1, "acb"], [1, -1, "bac"]]) {
    const positions = new Map(model.pinnedPositionChanges(projects, index, direction)
      .map(({ project, position }) => [project, position]));
    const order = [...projects].sort((a, b) => (positions.get(a) ?? a.position) - (positions.get(b) ?? b.position)
      || a.name.localeCompare(b.name));
    assert.equal(order.map(({ name }) => name).join(""), expected);
  }
});
