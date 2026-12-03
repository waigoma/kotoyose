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
