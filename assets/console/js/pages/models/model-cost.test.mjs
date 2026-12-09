import assert from "node:assert/strict";
import { test } from "node:test";
import { automaticCostLabel } from "./model-cost.js";

test("automatic cost labels follow the server's inclusive output price thresholds", () => {
  for (const [price, tier] of [[0, 1], [1, 1], [1.01, 2], [5, 2], [5.01, 3],
    [15, 3], [15.01, 4], [30, 4], [30.01, 5]]) {
    assert.equal(automaticCostLabel(price), `${"$".repeat(tier)} (auto)`, String(price));
  }
  for (const price of [null, undefined, NaN, -1]) assert.equal(automaticCostLabel(price), "Auto");
});
