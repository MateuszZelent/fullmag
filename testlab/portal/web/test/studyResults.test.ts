import assert from "node:assert/strict";
import { test } from "node:test";

import * as results from "../src/model/v3Helpers.ts";

test("the selected campaign belongs to the displayed study version, including an empty latest version", () => {
  const list = [
    { scenario_id: "other", version_id: "v2", campaign_id: "foreign" },
    { scenario_id: "rod", version_id: "v1", campaign_id: "old" },
    { scenario_id: "rod", version_id: "v2", campaign_id: "newest" },
    { scenario_id: "rod", version_id: "v2", campaign_id: "selected" },
  ];
  const switched = results.selectVersionCampaigns(list, "rod", "v2", "old");
  assert.deepEqual(switched.campaigns.map((c) => c.campaign_id), ["newest", "selected"]);
  assert.equal(switched.campaignId, "newest");
  assert.equal(results.selectVersionCampaigns(list, "rod", "v2", "selected").campaignId, "selected");
  assert.deepEqual(results.selectVersionCampaigns(list, "rod", "v3", "selected"), {
    campaigns: [], campaignId: null,
  });
});

test("a previous result cannot supply a different study, campaign or metric", () => {
  const response = { scenario_id: "rod", campaign_id: "c1", metric_key: "mz" };
  assert.ok(results.matchesCampaignResult(response, "rod", "c1", ""));
  assert.ok(results.matchesCampaignResult(response, "rod", "c1", "mz"));
  assert.equal(results.matchesCampaignResult(response, "rod", "c2", "mz"), false);
  assert.equal(results.matchesCampaignResult(response, "disk", "c1", "mz"), false);
  assert.equal(results.matchesCampaignResult(response, "rod", "c1", "mx"), false);
  assert.equal(results.matchesCampaignResult({ ...response, campaign_id: null }, "rod", "c1", "mz"), false);
});

test("a failed request and a change of GPU or metric hide stale measurements without trapping the filter", () => {
  const first = {
    scenario_id: "rod", metric_key: "mz", selected_gpu_uuid: "GPU-A",
    available_metrics: ["mz", "field"], available_gpus: [{ gpu_uuid: "GPU-A", gpu_model: null, host_node_id: null }],
  };
  const filter = { metric: "mz", gpuUuid: "GPU-A" };
  assert.equal(results.trendControlState(first, "rod", filter, null).data, first);
  const failed = results.trendControlState(first, "rod", filter, "HTTP 500");
  assert.equal(failed.data, null);
  assert.deepEqual(failed.metrics, ["mz", "field"]);
  assert.equal(results.trendControlState(first, "rod", { ...filter, gpuUuid: "GPU-B" }, null).data, null);
  assert.equal(results.trendControlState(first, "rod", { metric: "field", gpuUuid: "" }, null).data, null);
  assert.deepEqual(results.trendControlState(first, "other", filter, null).metrics, []);
  const gone = results.trendControlState({ ...first, available_gpus: [] }, "rod", filter, null);
  assert.ok(gone.missingGpu);
  const cpu = { ...first, metric_key: "field", selected_gpu_uuid: null, available_gpus: [] };
  assert.equal(results.trendControlState(cpu, "rod", { metric: "field", gpuUuid: "" }, null).data, cpu);
});

test("isolated nonzero residuals remain visible between exact zeros on a log chart", () => {
  const dots: number[][] = [];
  const lines: number[][] = [];
  const ctx = {
    beginPath() {}, stroke() {}, moveTo() {}, fill() {},
    arc(x: number, y: number) { dots.push([x, y]); },
    lineTo(x: number, y: number) { lines.push([x, y]); },
  };
  const xs = [0, 1, 2, 3, 4];
  const values = [0, 1e-22, 0, 1e-23, 1e-24];
  results.drawSeriesLine(ctx, xs, values, (x) => x, (y) => y, true);
  assert.deepEqual(dots, [[1, -22]]);
  assert.deepEqual(lines, [[4, -24]]);
  results.drawSeriesLine(ctx, [0, 1], [0, 0], (x) => x, (y) => y, false);
  assert.deepEqual(lines.at(-1), [1, 0]);
});
