import assert from "node:assert/strict";
import { test } from "node:test";
import { testlabApi } from "../src/api/client.ts";
import {
  axisTickIndices,
  comparisonPair,
  convergenceMetricLabel,
  describeDevice,
  distinguishSeriesLabels,
  formatCommitOrRunKey,
  isFailedNode,
  nearestDagNode,
} from "../src/model/resultPresentation.ts";

test("revision labels preserve actual identifiers even for isolated runs", () => {
  assert.equal(formatCommitOrRunKey("abcd12345678"), "abcd1234");
  assert.equal(formatCommitOrRunKey("run:run_abcd12345678"), "Próba abcd1234");
  assert.equal(formatCommitOrRunKey("run:other"), "Próba other");
  assert.equal(formatCommitOrRunKey(null), "—");
  assert.notEqual(formatCommitOrRunKey("run:run_1234"), formatCommitOrRunKey("run:run_5678"));
});

test("the web client requests global history ordering and keeps stderr tails opt-in", async t => {
  const calls: URL[] = [];
  t.mock.method(globalThis, "fetch", async (input: string) => {
    calls.push(new URL(input, "https://portal.invalid"));
    return Response.json({ logs: [], items: [] });
  });
  await testlabApi.getScenarioHistory("s/1", {
    sort: "duration_ms", direction: "asc", offset: 50, limit: 50, include_dirty: false, branch: "master",
  });
  await testlabApi.listAttemptLogs("a/1", { limit: 8, tailStderr: true });
  await testlabApi.listAttemptLogs("a/1", { afterId: 7 });
  assert.equal(calls[0]?.pathname, "/api/scenarios/s%2F1/history");
  assert.deepEqual(Object.fromEntries(calls[0]!.searchParams), {
    sort: "duration_ms", direction: "asc", limit: "50", offset: "50", include_dirty: "0", branch: "master",
  });
  assert.equal(calls[1]?.pathname, "/api/attempts/a%2F1/logs");
  assert.deepEqual(Object.fromEntries(calls[1]!.searchParams), { limit: "8", tail_stderr: "1" });
  assert.deepEqual(Object.fromEntries(calls[2]!.searchParams), { after_id: "7" });
});

test("comparison defaults stay distinct and discard unavailable selections", () => {
  assert.deepEqual(comparisonPair(["a", "b", "c"], "", ""), ["b", "c"]);
  assert.deepEqual(comparisonPair(["a", "b", "c"], "c", ""), ["c", "b"]);
  assert.deepEqual(comparisonPair(["a", "b", "c"], "b", "b"), ["a", "b"]);
  assert.deepEqual(comparisonPair(["a", "b", "c"], "old", "missing"), ["b", "c"]);
  assert.deepEqual(comparisonPair(["a"], "", ""), ["", "a"]);
  assert.deepEqual(comparisonPair([], "", ""), ["", ""]);
});

test("sweep entries with the same variant name have distinct keyboard and table labels", () => {
  const series = [
    { label: "FDM", run_id: "run_12345678abc" },
    { label: "FEM", run_id: "run_b" },
    { label: "FDM", run_id: "run_90000000def" },
  ];
  assert.deepEqual(distinguishSeriesLabels(series).map(item => item.label), [
    "FDM · Próba 12345678", "FEM", "FDM · Próba 90000000",
  ]);
  assert.equal(series[0]?.label, "FDM");
});

test("ticks retain endpoints when space permits, with no overlapping text in compact panels", () => {
  assert.deepEqual(axisTickIndices(0, 100, 50), []);
  assert.deepEqual(axisTickIndices(1, 100, 50), [0]);
  assert.deepEqual(axisTickIndices(2, 20, 50), [1]);
  for (const width of [110, 251, 700, 1600]) {
    const ticks = axisTickIndices(50, width, 78);
    assert.equal(ticks[0], 0);
    assert.equal(ticks.at(-1), 49);
    for (let i = 1; i < ticks.length; ++i) {
      assert.ok((ticks[i]! - ticks[i - 1]!) * width / 49 >= 78);
    }
  }
});

test("device copy separates intent, confirmation, contradiction and legacy data", () => {
  assert.deepEqual(describeDevice(null, "gpu"), { label: "Brak potwierdzenia", intent: "Żądano GPU" });
  assert.deepEqual(describeDevice("cpu", "gpu", "unused"), { label: "CPU", intent: "Żądano GPU" });
  assert.deepEqual(describeDevice("gpu", "gpu", "RTX"), { label: "GPU · RTX", intent: null });
  assert.deepEqual(describeDevice(null, null), { label: "Brak potwierdzenia", intent: null });
  assert.equal(convergenceMetricLabel("error"), "Błąd");
  assert.equal(convergenceMetricLabel("err_mz"), "Błąd mz");
  assert.equal(convergenceMetricLabel("mz"), "Błąd mz");
});

test("DAG navigation chooses a node in the requested direction and stays in the graph", () => {
  const nodes = [
    { x: 0, y: 50 }, { x: 200, y: 0 }, { x: 200, y: 100 }, { x: 400, y: 50 },
  ];
  assert.equal(nearestDagNode(nodes, 1, "ArrowDown"), 2);
  assert.equal(nearestDagNode(nodes, 2, "ArrowLeft"), 0);
  assert.equal(nearestDagNode(nodes, 1, "ArrowRight"), 3);
  assert.equal(nearestDagNode(nodes, 1, "ArrowUp"), 1);
  assert.equal(nearestDagNode(nodes, 2, "Home"), 0);
  assert.equal(nearestDagNode(nodes, 1, "End"), 3);
  assert.ok(isFailedNode({ status: "completed", fidelity_status: "diverged" }));
  assert.ok(isFailedNode({ status: "completed", physics_verdict: "blocked_by_fidelity" }));
  assert.ok(!isFailedNode({ status: "completed", physics_verdict: "passed" }));
});
