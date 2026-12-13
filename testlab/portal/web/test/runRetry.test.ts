import assert from "node:assert/strict";
import { test } from "node:test";

import type { LabRunRecord } from "@testlab/contracts";
import { planRunRetry } from "../src/model/runRetry.ts";

const spec = {
  engine: "fullmag", device: "gpu", precision: "double", discretization: "fem", variant_id: "field",
  script_path: "variants/field.py", effective_script_sha256: "f".repeat(64),
  sweep_param_name: "h", sweep_param_value: "1 nm", sweep_param_numeric: 1e-9, sweep_param_unit: "m",
} as const;
const run = {
  lab_run_id: "r1", scenario_id: "study", version_id: "study@v1", status: "completed", attempts: [],
  requested_solver_spec: spec, campaign_id: "cmp", campaign_node_id: "A", mode: "solver_headless",
  requested_lane: "fem_gpu", resolved_lane: "fem_cpu", requested_profile: "solver-fem-double",
  environment_id: "gpu-lab", requested_node_id: "local", allocated_node_id: "local",
  target_checkout: "master", requested_ref: "master", requested_target_kind: "latest_remote_master",
  target_commit: "a".repeat(40), executed_commit_sha: "a".repeat(40), provision_mode: "none",
} as unknown as LabRunRecord;

test("retry pins the original request, solver script and sweep point without mutating its campaign", () => {
  const { request } = planRunRetry(run);
  assert.deepEqual(request, {
    scenario_id: "study", version_id: "study@v1", environment_id: "gpu-lab",
    requested_profile: "solver-fem-double", requested_lane: "fem_gpu", requested_solver_spec: spec,
    sweep_param_name: "h", sweep_param_value: "1 nm", target_node_id: "local",
    target_ref_kind: "commit_sha", target_ref: null, target_checkout: null, target_commit: run.target_commit,
    target_dirty: false, provision_mode: "none", force_rerun: true,
  });
  assert.equal("campaign_id" in request, false);
  assert.equal("campaign_node_id" in request, false);
  assert.equal(run.target_checkout, "master");
});

test("incomplete or locally modified attempts require review instead of changing their inputs", () => {
  for (const patch of [
    { target_dirty: true }, { executed_worktree_state: "dirty" }, { commit_mismatch: true },
    { executed_commit_sha: "b".repeat(40) }, { requested_solver_spec: null }, { requested_profile: "" },
    { environment_id: "" }, { target_commit: null, executed_commit_sha: null },
    { requested_solver_spec: { ...spec, effective_script_sha256: null } },
    { requested_solver_spec: null, campaign_id: null, campaign_node_id: null, sweep_param_name: "k" },
    { status: "running" }, { status: "reconciling" }, { status: "queued" },
  ]) {
    const plan = planRunRetry({ ...run, ...patch } as LabRunRecord);
    assert.equal(plan.request, null, JSON.stringify(patch));
    assert.ok(plan.reason);
  }
});

test("UI retry never borrows a different checkout, a lane or settings from the open study", () => {
  const ui = {
    ...run, requested_solver_spec: null, campaign_id: null, campaign_node_id: null, mode: "ui",
    requested_target_kind: null, requested_ref: null, target_commit: null, executed_commit_sha: null,
    target_checkout: null, requested_node_id: null, requested_profile: "chromium-headless",
    requested_lane: null, resolved_lane: null, environment_id: "env-app-ui", provision_mode: null,
  } as LabRunRecord;
  const { request } = planRunRetry(ui);
  assert.ok(request);
  assert.equal(request.target_commit, null);
  assert.equal(request.target_ref_kind, null);
  assert.equal(request.requested_lane, null);
  assert.equal(request.requested_solver_spec, null);
  assert.equal(request.requested_profile, "chromium-headless");
  assert.equal(request.environment_id, "env-app-ui");
  assert.equal(request.provision_mode, null);
  assert.equal(request.target_node_id, null);
});
