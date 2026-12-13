import assert from "node:assert/strict";
import { test } from "node:test";

import type { RegressionMatrixRow } from "@testlab/contracts";
import { matrixSummaryFromCatalog, selectMatrixReruns } from "../src/model/v2Helpers.ts";

test("the unfiltered master matrix can show current catalog counts before the matrix responds", () => {
  const counts = { total: 14, needs_rerun: 4, never_run: 3, stale_unrelated: 1, current: 4, unknown: 2 };
  assert.deepEqual(matrixSummaryFromCatalog(counts), {
    total_scenarios: 14, needs_rerun_count: 4, never_run_count: 3, stale_unrelated_count: 1,
    current_count: 4, unknown_count: 2,
  });
  assert.equal(matrixSummaryFromCatalog(null), null);
});

test("reruns pick only eligible visible rows, leaving unknown and hidden tests alone", () => {
  const rows = ["needs_rerun", "never_run", "unknown", "current", "needs_rerun"].map(
    (status, i) => ({ scenario_id: "s" + i, freshness: { status } }) as RegressionMatrixRow,
  );
  assert.deepEqual(selectMatrixReruns(rows.slice(0, 4), false), ["s0"]);
  assert.deepEqual(selectMatrixReruns(rows.slice(1), true), ["s1", "s4"]);
  assert.deepEqual(selectMatrixReruns([{ ...rows[0]!, freshness: null }], true), []);
});
