import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test, type TestContext } from "node:test";

import type { ProvisionSlotRecord } from "@testlab/contracts";
import { TestLabStore } from "@testlab/orchestration";
import { ReconcileSupervisorLoop } from "../dist/reconcile-supervisor.js";

const sha = "b".repeat(40);
const project = "fullmag-worktree-valid-slot-1-1234567890abcdef";
const agent = { node_id: "local-test", claimed_by: "prov-local" };

function checkout(t: TestContext, options: {
  gpu?: boolean;
  persistent?: boolean;
  mode?: "solver_headless" | "ui";
  needsFrontend?: boolean;
} = {}) {
  const { gpu, persistent } = options;
  const mode = options.mode ?? "solver_headless";
  const isUi = mode === "ui";
  const needsFrontend = options.needsFrontend ?? isUi;
  const environment = isUi ? "env-fullmag-ui" : gpu ? "env-fullmag-solver-gpu" : "env-fullmag-solver";
  const profile = isUi ? "fullmag-chromium" : gpu ? "fullmag-solver-gpu" : "fullmag-solver-cpu";
  const dir = mkdtempSync(path.join(tmpdir(), "fmv-late-checkout-"));
  const config = { dbPath: persistent ? path.join(dir, "hub.sqlite") : ":memory:", artifactsDir: dir };
  let store = new TestLabStore(config);
  t.after(() => {
    store.close();
    rmSync(dir, { recursive: true, force: true });
  });
  const scenario = store.createScenarioDraft({
    scenario_id: "late-checkout", title: "Checkout handover", goal: "Release a late environment",
    mode,
    ...(isUi ? { ui_scope: "interface_only" as const } : {}),
    target: isUi ? "fullmag-app" : "fullmag-solver", profile,
    steps: [{ step_id: "s1", action: isUi ? "Open workspace" : "Run" }],
    assertions: isUi
      ? [{ assertion_id: "ui-ready", step_id: "s1", kind: "ui.visible", locator: { test_id: "root" }, expected: true }]
      : [
          { assertion_id: "solver", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "field", step_id: "s1", kind: "numeric.close",
            actual: { artifact: "observables.json", field: "mz" }, reference: { field: "mz" },
            expected_value: 1, atol: 1e-5, rtol: 0, unit: "1",
          },
        ],
  });
  store.enqueueRun({
    scenario_id: scenario.scenario_id, environment_id: environment,
    requested_profile: profile, target_commit: sha, target_ref_kind: "commit_sha", target_ref: sha,
    ...(isUi
      ? {}
      : {
          requested_solver_spec: {
            engine: "fullmag", device: gpu ? "gpu" : "cpu", discretization: "fdm", precision: gpu ? "single" : "double",
          },
        }),
    force_rerun: true,
  });
  const worker_id = isUi ? "test-ui" : "test-solver";
  const a = store.claimNextAttempt({
    worker_id, worker_type: isUi ? "runner-ui" : "runner-solver", node_id: agent.node_id,
    environment_ids: [environment],
    capabilities: isUi
      ? ["chromium", "playwright", "fullmag-checkout-provision"]
      : ["solver", gpu ? "gpu" : "cpu", "fullmag-checkout-provision"],
    ...(gpu && !isUi ? { gpu_devices: [{ uuid: "GPU-1234", model: "NVIDIA RTX", index: 0 }] } : {}),
  })!;
  assert.equal(a.requested_commit_sha, sha);
  if (gpu && !isUi) assert.equal(a.allocated_gpu?.uuid, "GPU-1234");
  const id = a.attempt_id;
  const lease = { worker_id, lease_token: a.lease_token, lease_generation: a.lease_generation };
  store.updateAttemptStage(id, { ...lease, stage_key: "checkout_build", status: "running" });
  const job = store.enqueueProvisionJob({
    attempt_id: id, node_id: agent.node_id, lane: "build_up", requested_commit_sha: sha,
    payload: { mode: "reuse_or_build", needs_frontend: needsFrontend, worker_id, target_commit: sha },
  });
  assert.equal(store.claimNextProvisionJob({ ...agent, lanes: ["build_up"] })?.job_id, job.job_id);
  const slot: ProvisionSlotRecord = {
    node_id: agent.node_id, slot_id: "valid-slot-1", compose_project: project,
    state: "leased", current_commit_sha: sha, leased_attempt_id: id, leased_recorder_session_id: null,
    frontend_ready: isUi, free_disk_bytes: null, block_reason: null, updated_at: new Date().toISOString(),
  };
  const resources = {
    backend_container: project + "-backend-1",
    attached_container: isUi ? "fullmagvalid-remote-runner-runner-ui-1" : "fullmagvalid-remote-runner-runner-solver-1",
    ephemeral_dir: "/tmp/testlab-ephemeral-" + id, attached_network: project + "_fullmag",
  };
  return {
    id, resources, slot,
    report: (fields: Partial<ProvisionSlotRecord> = {}) => store.upsertProvisionSlot({ ...slot, ...fields }),
    ready: (fields: Record<string, unknown> = {}) => store.completeProvisionJob({
      claimed_by: agent.claimed_by, job_id: job.job_id, status: "completed",
      result: { ...resources, slot_id: slot.slot_id, commit_sha: sha, compose_project: project, ...fields },
    }),
    finish(
      cancel = false,
      started = false,
      readinessStatus?: "skipped" | "running" | "pending" | "failed" | "completed",
    ) {
      store.updateAttemptStage(id, { ...lease, stage_key: "checkout_build", status: started ? "completed" : "failed" });
      if (isUi) {
        store.updateAttemptStage(id, { ...lease, stage_key: "readiness", status: readinessStatus ?? "skipped" });
      }
      store.updateAttemptStage(id, { ...lease, stage_key: "execution", status: started ? "running" : "skipped" });
      if (cancel) store.cancelRun(a.lab_run_id);
      store.completeAttempt(id, {
        ...lease, status: cancel ? "cancelled" : "failed", verdict: cancel ? "cancelled" : "timed_out",
        ...(isUi ? {} : { solver_completed: false }),
        target_execution_id: started ? "native-run" : null,
      });
    },
    queueExecution() {
      store.enqueueProvisionJob({
        attempt_id: id, node_id: agent.node_id, lane: "build_up", requested_commit_sha: sha,
        payload: { mode: "exec_solver", worker_id, ...resources },
      });
    },
    restart() { store.close(); store = new TestLabStore(config); },
    tick: () => new ReconcileSupervisorLoop({ store }).tickOnce(),
    claim: () => store.claimNextProvisionJob({ ...agent, lanes: ["cleanup"] }),
    done: (job_id: string) => store.completeProvisionJob({ job_id, claimed_by: agent.claimed_by, status: "completed" }),
  };
}

for (const timing of ["timeout before ready", "cancel during handover"] as const) {
  test(`late solver checkout is cleaned once after restart: ${timing}`, async (t) => {
    const x = checkout(t, { persistent: true, gpu: timing === "cancel during handover" });
    if (timing === "timeout before ready") x.finish();
    x.report();
    await x.tick();
    assert.equal(x.claim(), null, "still building");
    x.ready();
    if (timing === "cancel during handover") {
      await x.tick();
      assert.equal(x.claim(), null, "worker still owns the lease");
      x.finish(true);
    }
    x.restart();
    await x.tick();
    await x.tick();
    const job = x.claim();
    assert.ok(job, "missing cleanup of the abandoned checkout");
    assert.equal(job.attempt_id, x.id);
    assert.equal(job.requested_commit_sha, sha);
    assert.equal(job.slot_id, x.slot.slot_id);
    assert.equal(job.payload.mode, "cleanup");
    assert.equal(job.payload.reason, "LATE_SOLVER_CHECKOUT");
    assert.equal(job.node_id, agent.node_id);
    assert.ok(!job.payload.force_evict);
    for (const [k, v] of Object.entries(x.resources)) assert.equal(job.payload[k], v);
    await x.tick();
    assert.equal(x.claim(), null);
    x.done(job.job_id);
    await x.tick();
    assert.equal(x.claim(), null, "a stale slot update must not replay completed cleanup");
  });
}

test("a late report must match the attempt, checkout and recorder owner", async (t) => {
  const x = checkout(t);
  x.finish();
  x.ready();
  for (const other of [
    { leased_attempt_id: "other" }, { leased_recorder_session_id: "recorder" },
    { current_commit_sha: "f".repeat(40) }, { compose_project: project + "-other" },
  ]) {
    x.report(other);
    await x.tick();
    assert.equal(x.claim(), null);
  }
  x.report();
  await x.tick();
  assert.ok(x.claim(), "matching ownership can now be proved");
});

test("a mismatched ephemeral workspace cannot be cleaned", async (t) => {
  const x = checkout(t);
  x.report();
  x.ready({ ephemeral_dir: "/tmp/testlab-ephemeral-other" });
  x.finish();
  await x.tick();
  assert.equal(x.claim(), null);
});

test("a solver that started execution remains subject to native reconciliation", async (t) => {
  const x = checkout(t);
  x.report();
  x.ready();
  x.finish(false, true);
  await x.tick();
  assert.equal(x.claim(), null);
});

test("a queued solver job prevents cleanup even without a native target ID", async (t) => {
  const x = checkout(t);
  x.report();
  x.ready();
  x.queueExecution();
  x.finish();
  await x.tick();
  assert.equal(x.claim(), null);
});

for (const timing of ["timeout before ready", "cancel during handover"] as const) {
  test(`late UI checkout is cleaned once after restart without evicting warm slot: ${timing}`, async (t) => {
    const x = checkout(t, { persistent: true, mode: "ui" });
    if (timing === "timeout before ready") x.finish();
    x.report();
    await x.tick();
    assert.equal(x.claim(), null, "still building");
    x.ready();
    if (timing === "cancel during handover") {
      await x.tick();
      assert.equal(x.claim(), null, "worker still owns the lease");
      x.finish(true);
    }
    x.restart();
    await x.tick();
    await x.tick();
    const job = x.claim();
    assert.ok(job, "missing cleanup of the abandoned UI checkout");
    assert.equal(job.attempt_id, x.id);
    assert.equal(job.requested_commit_sha, sha);
    assert.equal(job.slot_id, x.slot.slot_id);
    assert.equal(job.payload.mode, "cleanup");
    assert.equal(job.payload.reason, "LATE_UI_CHECKOUT");
    assert.equal(job.payload.needs_frontend, true);
    assert.equal(job.node_id, agent.node_id);
    assert.ok(!job.payload.force_evict);
    for (const [k, v] of Object.entries(x.resources)) assert.equal(job.payload[k], v);
    await x.tick();
    assert.equal(x.claim(), null);
    x.done(job.job_id);
    await x.tick();
    assert.equal(x.claim(), null, "a stale slot update must not replay completed UI cleanup");
  });
}

test("a UI attempt whose readiness stage is not skipped is blocked even when checkout_build failed", async (t) => {
  for (const status of ["running", "pending", "failed"] as const) {
    const x = checkout(t, { mode: "ui" });
    x.report();
    x.ready();
    x.finish(false, false, status);
    await x.tick();
    assert.equal(x.claim(), null, `readiness=${status} must fence late UI cleanup`);
  }
});

test("a UI attempt whose build_up payload had needs_frontend=false is not cleaned by late UI sweep", async (t) => {
  const x = checkout(t, { mode: "ui", needsFrontend: false });
  x.report();
  x.ready();
  x.finish();
  await x.tick();
  assert.equal(x.claim(), null);
});
