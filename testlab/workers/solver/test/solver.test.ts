import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";

import { createPortalServer } from "@testlab/api";
import { TestLabStore } from "@testlab/orchestration";
import type { CertifiedAttemptResult, LabRunRecord, TelemetrySampleRow } from "@testlab/contracts";
import { parseNvidiaSmiGpuList } from "@testlab/worker-common";

import {
  createSolverRunnerLoop,
  parseExpectOutputs,
  ProcessSolverTargetAdapter,
} from "../dist/index.js";

it("selects the native field writer for FEM and CUDA while preserving CPU-only FDM snapshots", async (t) => {
  const root = mkdtempSync(path.join(os.tmpdir(), "testlab-solver-field-storage-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const adapter = new ProcessSolverTargetAdapter({ gpuProbe: async () => ({ sample: null, unavailableReason: "TEST_NO_GPU_DEVICE" }) });
  const noop = async () => {};
  writeFileSync(path.join(root, "scenario.py"),
    "import os\nprint('writer=' + os.environ.get('FULLMAG_ARTIFACT_FIELD_STORAGE', 'unset'), flush=True)\n");
  for (const [discretization, device, expected] of [
    ["fdm", "cpu", "json"], ["fdm", "gpu", "zarr"], ["fem", "cpu", "zarr"], ["fem", "gpu", "zarr"],
  ] as const) {
    const out = mkdtempSync(path.join(root, "attempt-"));
    let writer = "";
    const result = await adapter.executeAttempt({
      workDir: out, packageDir: root, outputDir: out, signal: new AbortController().signal,
      assignment: {
        attempt_id: "attempt", scenario_id: "scenario", version_id: "v1", requested_profile: "solver-" + device,
        environment: { capabilities: [] }, evidence_tier: "runtime_solver", manifest: { assertions: [] },
        requested_solver_spec: { engine: "fullmag", discretization, device, precision: "double" },
      },
      appendLog: (_stage: string, line: string) => {
        if (line.startsWith("writer=")) writer = line.slice(7).trim();
      },
      isCancelled: () => false, isTimedOut: () => false, updateStage: noop, flushLogs: noop, emitEvent: noop,
      setTargetExecutionId: noop, uploadFile: noop, uploadArtifact: noop,
    } as Parameters<ProcessSolverTargetAdapter["executeAttempt"]>[0]);
    assert.equal(result.solverExitCode, 0);
    assert.equal(writer, expected, discretization + "/" + device);
  }
});

it("attributes a runtime solver's binary to its executed stages even when a different checkout is ready", async () => {
  const root = mkdtempSync(path.join(os.tmpdir(), "testlab-solver-identity-"));
  const nativeBuild = {
    git_commit: "a".repeat(40), source_snapshot_sha256: "1".repeat(64),
    worktree_state: "clean", built_at_utc: "2026-12-09T12:00:00Z",
  };
  const provisionedBuild = { ...nativeBuild, git_commit: "b".repeat(40) };
  const adapter = new ProcessSolverTargetAdapter({ gpuProbe: async () => ({ sample: null, unavailableReason: "TEST_NO_GPU_DEVICE" }) });
  try {
    for (const [tier, recorded, expected] of [
      ["runtime_solver", nativeBuild, nativeBuild], ["runtime_solver", null, null],
      ["runtime_api", null, provisionedBuild],
    ] as const) {
      const out = mkdtempSync(path.join(root, "attempt-"));
      const receipt = { run_id: "native-run", resolved_lane: "fdm_cpu", build_identity: recorded };
      writeFileSync(path.join(root, "scenario.py"),
        "import os\nassert os.environ.get('FULLMAGVALID_ENERGY_RATIO') == " + (recorded ? "'1'" : "None") + "\n" +
        "from pathlib import Path\nPath('fullmag_execution.json').write_text(" + JSON.stringify(JSON.stringify(receipt)) + ")\n");
      const noop = async () => {};
      const result = await adapter.executeAttempt({
        workDir: out, packageDir: root, outputDir: out, signal: new AbortController().signal,
        assignment: {
          attempt_id: "attempt", scenario_id: "scenario", version_id: "v1", requested_profile: "solver-cpu",
          environment: { capabilities: [] }, evidence_tier: tier, target_checkout: "selected-checkout",
          manifest: { assertions: recorded ? [{
            kind: "numeric.close", actual: { artifact: "observables.json", field: "energy_ratio_R" },
          }] : [] },
        },
        provisionFullmagCheckout: async () => ({
          checkoutId: "selected-checkout", commitSha: provisionedBuild.git_commit, targetUrl: "http://backend",
        }),
        fetchFullmagBuildIdentity: async () => provisionedBuild,
        isCancelled: () => false, isTimedOut: () => false,
        updateStage: noop, appendLog: noop, flushLogs: noop, emitEvent: noop,
        setTargetExecutionId: noop, uploadFile: noop, uploadArtifact: noop,
      } as Parameters<ProcessSolverTargetAdapter["executeAttempt"]>[0]);
      assert.equal(result.status, "completed");
      assert.equal(result.executedCommitSha, provisionedBuild.git_commit);
      assert.deepEqual(result.buildIdentity, expected);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

async function startPortal(workerToken: string, workerId = "runner-solver-test-1") {
  const dir = mkdtempSync(path.join(os.tmpdir(), "testlab-solver-e2e-"));
  const store = new TestLabStore({
    dbPath: path.join(dir, "db", "testlab.sqlite"),
    artifactsDir: path.join(dir, "artifacts"),
  });
      const server = createPortalServer({
    store,
    workerCredentials: [
      {
        token: workerToken,
        worker_id: workerId,
        worker_type: "runner-solver",
        allowed_environment_ids: [
          "env-solver-cpu",
          "env-solver-gpu",
          "env-fullmag-solver",
          "env-fullmag-solver-gpu",
          "env-mumax3-oracle",
        ],
      },
    ],
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address() as AddressInfo;
  const baseUrl = `http://127.0.0.1:${address.port}`;
  return {
    dir,
    baseUrl,
    store,
    server,
    async stop() {
      await new Promise<void>((resolve, reject) =>
        server.close((err) => (err ? reject(err) : resolve())),
      );
      store.close();
      rmSync(dir, { recursive: true, force: true });
    },
  };
}

describe("runner-solver real Python execution, telemetry.jsonl, and portal verification", () => {
  it("executes scenario.py in isolation, strips worker token, collects telemetry.jsonl, and verifies pass/fail/incomplete/missing-GPU", async () => {
    const portal = await startPortal("secret-worker-token-stage2");
    try {
      // Register approved neutral reference artifact
      const refRes = await fetch(`${portal.baseUrl}/api/references`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          name: "neutral-oscillator-ref",
          unit: "1",
          source_description: "Analytical scalar and curve baseline",
          approved_by: "physics-reviewer",
          data: { scalar_value: 2.5, series: [1.0, 2.0, 3.0] },
        }),
      });
      assert.equal(refRes.status, 201);
      const { reference } = (await refRes.json()) as { reference: { sha256: string } };

      const makeScript = (scalarVal: number) => `
import json, math, os
from pathlib import Path

assert "TESTLAB_WORKER_TOKEN" not in os.environ, "Worker credentials must never leak to scenario.py!"
out_dir = Path(os.environ["TESTLAB_OUTPUT_DIR"])
# Small deterministic computation so CPU time & RAM are measurable
total = sum(math.sin(i * 0.001) ** 2 + math.cos(i * 0.001) ** 2 for i in range(40000))
payload = {
    "unit": "1",
    "scalar_value": ${scalarVal},
    "series": [1.0, 2.0, 3.0],
    "checksum": round(total, 3),
}
(out_dir / "result_summary.json").write_text(json.dumps(payload, indent=2), encoding="utf-8")
print("solver completed:", os.environ["TESTLAB_TARGET_EXECUTION_ID"])
`.trimStart();

      // 1. Create PASS scenario
      const passScenarioRes = await fetch(`${portal.baseUrl}/api/scenarios`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "solver-real-pass",
          title: "Real Python pass test",
          goal: "Execute Python script and match registered reference within tolerance.",
          mode: "solver_headless",
          profile: "solver-cpu-default",
          entrypoint_source: makeScript(2.50001),
          steps: [{ step_id: "s1", action: "Run neutral Python computation." }],
          assertions: [
            { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
            {
              assertion_id: "a2",
              step_id: "s1",
              kind: "numeric.close",
              actual: { artifact: "result_summary.json", field: "scalar_value" },
              reference: { sha256: reference.sha256, field: "scalar_value" },
              unit: "1",
              atol: 1e-4,
              rtol: 1e-4,
            },
          ],
        }),
      });
      assert.equal(passScenarioRes.status, 201);

      // 2. Create FAIL (exceeded tolerance) scenario
      const failScenarioRes = await fetch(`${portal.baseUrl}/api/scenarios`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "solver-real-fail",
          title: "Real Python exceeded tolerance test",
          goal: "Confirm portal rejects values outside tolerance.",
          mode: "solver_headless",
          profile: "solver-cpu-default",
          entrypoint_source: makeScript(3.1),
          steps: [{ step_id: "s1", action: "Run neutral Python computation with drift." }],
          assertions: [
            { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
            {
              assertion_id: "a2",
              step_id: "s1",
              kind: "numeric.close",
              actual: { artifact: "result_summary.json", field: "scalar_value" },
              reference: { sha256: reference.sha256, field: "scalar_value" },
              unit: "1",
              atol: 1e-4,
              rtol: 1e-4,
            },
          ],
        }),
      });
      assert.equal(failScenarioRes.status, 201);

      // 3. Create INCOMPLETE (missing reference) scenario
      const noRefRes = await fetch(`${portal.baseUrl}/api/scenarios`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "solver-real-noref",
          title: "Real Python missing reference test",
          goal: "Confirm portal marks missing reference as incomplete.",
          mode: "solver_headless",
          profile: "solver-cpu-default",
          entrypoint_source: makeScript(2.5),
          steps: [{ step_id: "s1", action: "Run neutral Python computation without registered reference." }],
          assertions: [
            { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
            {
              assertion_id: "a2",
              step_id: "s1",
              kind: "numeric.close",
              actual: { artifact: "result_summary.json", field: "scalar_value" },
              reference: { sha256: "e".repeat(64), field: "scalar_value" },
              unit: "1",
              atol: 1e-4,
              rtol: 1e-4,
            },
          ],
        }),
      });
      assert.equal(noRefRes.status, 201);

      // Enqueue all 4 runs (pass CPU, fail CPU, missing ref CPU, missing GPU telemetry)
      const enqueue = async (body: Record<string, unknown>) => {
        const res = await fetch(`${portal.baseUrl}/api/runs`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(body),
        });
        assert.equal(res.status, 202);
        return (await res.json()) as { lab_run_id: string; attempt_id: string };
      };

      const runPass = await enqueue({ scenario_id: "solver-real-pass" });
      const runFail = await enqueue({ scenario_id: "solver-real-fail" });
      const runNoRef = await enqueue({ scenario_id: "solver-real-noref" });
      const runMissingGpu = await enqueue({
        scenario_id: "solver-real-pass",
        environment_id: "env-solver-gpu",
        requested_profile: "solver-gpu-default",
      });

      const adapter = new ProcessSolverTargetAdapter({
        samplePeriodMs: 50,
        gpuProbe: async () => ({ sample: null, unavailableReason: "TEST_NO_GPU_DEVICE" }),
      });
      const loop = createSolverRunnerLoop({
        baseUrl: portal.baseUrl,
        workerId: "runner-solver-test-1",
        workerToken: "secret-worker-token-stage2",
        gpuDevices: [{ uuid: "GPU-TEST-NO-TELEM", model: "Mock RTX 4090", index: 0 }],
        adapter,
      });

      assert.equal(await loop.runOnce(), true);
      assert.equal(await loop.runOnce(), true);
      assert.equal(await loop.runOnce(), true);
      assert.equal(await loop.runOnce(), true);
      assert.equal(await loop.runOnce(), false);

      // Verify Case 1: PASS + telemetry.jsonl bound to attempt_id & target_execution_id
      const passResultRes = await fetch(`${portal.baseUrl}/api/attempts/${runPass.attempt_id}/result`);
      assert.equal(passResultRes.status, 200);
      const { result: passResult } = (await passResultRes.json()) as { result: CertifiedAttemptResult };
      assert.equal(passResult.verdict, "passed");
      assert.equal(passResult.physical_verification_passed, true);
      assert.equal(passResult.telemetry_complete, true);
      assert.ok(passResult.target_execution_id?.startsWith("exec_"));
      assert.ok((passResult.telemetry_summary?.cpu_time_s ?? -1) >= 0);
      assert.ok((passResult.telemetry_summary?.ram_peak_bytes ?? 0) > 0);

      const telemetryRes = await fetch(
        `${portal.baseUrl}/api/attempts/${runPass.attempt_id}/artifacts/telemetry.jsonl`,
      );
      assert.equal(telemetryRes.status, 200);
      const telemetryLines = (await telemetryRes.text())
        .trim()
        .split("\n")
        .map((line) => JSON.parse(line) as TelemetrySampleRow);
      assert.ok(telemetryLines.length >= 2);
      for (const row of telemetryLines) {
        assert.equal(row.attempt_id, runPass.attempt_id);
        assert.equal(row.target_execution_id, passResult.target_execution_id);
      }

      // Verify Case 2: FAIL on exceeded tolerance
      const failResultRes = await fetch(`${portal.baseUrl}/api/attempts/${runFail.attempt_id}/result`);
      const { result: failResult } = (await failResultRes.json()) as { result: CertifiedAttemptResult };
      assert.equal(failResult.verdict, "failed");
      assert.equal(failResult.physical_verification_passed, false);

      // Verify Case 3: INCOMPLETE on missing reference
      const noRefResultRes = await fetch(`${portal.baseUrl}/api/attempts/${runNoRef.attempt_id}/result`);
      const { result: noRefResult } = (await noRefResultRes.json()) as { result: CertifiedAttemptResult };
      assert.equal(noRefResult.verdict, "incomplete");
      assert.ok(noRefResult.verification_reasons.some((r) => r.includes("MISSING_REFERENCE_ARTIFACT")));

      // Verify Case 4: INCOMPLETE on missing GPU telemetry, physical comparison preserved
      const gpuResultRes = await fetch(
        `${portal.baseUrl}/api/attempts/${runMissingGpu.attempt_id}/result`,
      );
      const { result: gpuResult } = (await gpuResultRes.json()) as { result: CertifiedAttemptResult };
      assert.equal(gpuResult.verdict, "incomplete");
      assert.equal(gpuResult.physical_verification_passed, true);
      assert.equal(gpuResult.telemetry_complete, false);
      assert.ok(gpuResult.telemetry_summary?.missing_required_metrics.includes("gpu_util_pct"));
      assert.ok(gpuResult.telemetry_summary?.missing_required_metrics.includes("vram_peak_bytes"));

      // Verify Case 5: Multi-GPU host pins attempt to assigned UUID and isolates telemetry VRAM (never sums neighboring GPUs)
      const runMultiGpu = await enqueue({
        scenario_id: "solver-real-pass",
        environment_id: "env-solver-gpu",
        requested_profile: "solver-gpu-default",
      });
      const multiGpuAdapter = new ProcessSolverTargetAdapter({
        samplePeriodMs: 50,
        gpuProbe: async () => ({
          samples: [
            {
              deviceId: "GPU-AAA",
              model: "NVIDIA GeForce RTX 4090",
              driverVersion: "560.35.03",
              gpuUtilPct: 60,
              vramUsedBytes: 1024 * 1024 * 1024,
              exclusive: true,
            },
            {
              deviceId: "GPU-BBB",
              model: "NVIDIA GeForce RTX 4090",
              driverVersion: "560.35.03",
              gpuUtilPct: 80,
              vramUsedBytes: 2048 * 1024 * 1024,
              exclusive: true,
            },
          ],
        }),
      });
      const multiLoop = createSolverRunnerLoop({
        baseUrl: portal.baseUrl,
        workerId: "runner-solver-test-1",
        workerToken: "secret-worker-token-stage2",
        gpuDevices: [
          { uuid: "GPU-AAA", model: "NVIDIA GeForce RTX 4090", index: 0, vram_total_mb: 24564 },
          { uuid: "GPU-BBB", model: "NVIDIA GeForce RTX 4090", index: 1, vram_total_mb: 24564 },
        ],
        adapter: multiGpuAdapter,
      });
      assert.equal(await multiLoop.runOnce(), true);
      const multiRes = await fetch(
        `${portal.baseUrl}/api/attempts/${runMultiGpu.attempt_id}/result`,
      );
      const { result: multiResult } = (await multiRes.json()) as { result: CertifiedAttemptResult };
      assert.equal(multiResult.verdict, "passed");
      assert.equal(multiResult.telemetry_complete, true);
      assert.equal(multiResult.telemetry_summary?.gpu_devices?.length, 1);
      assert.equal(multiResult.telemetry_summary?.gpu_device_id, "GPU-AAA");
      assert.equal(multiResult.telemetry_summary?.vram_peak_bytes, 1024 * 1024 * 1024);
      // The neutral Python fixture produces no native device metadata.
      assert.equal(multiResult.gpu_uuid, null);
      assert.equal(multiResult.gpu_model, null);
    } finally {
      await portal.stop();
    }
  });

  it("propagates FULLMAGVALID_SOLVER_SPEC_JSON via fullmagvalid_harness, executes variant override scripts, and runs Mumax3OracleAdapter cleanly (plus fail-closed missing_oracle_capability)", async () => {
    const portal = await startPortal("secret-v3-worker-token", "runner-solver-v3");
    const fakeBinDir = mkdtempSync(path.join(os.tmpdir(), "fake-mumax3-"));
    try {
      const fakeMumaxBin = path.join(fakeBinDir, "mumax3");
      writeFileSync(
        fakeMumaxBin,
        `#!/bin/sh
if [ "$1" = "-v" ]; then
  echo "mumax3 3.10_mock CUDA 12.4"
  exit 0
fi
if [ "$1" = "-I" ]; then
  shift 3
  echo '[{"uuid":"GPU-MOCK-4090","name":"NVIDIA GeForce RTX 4090"}]' >&3
  exec 3>&-
  exec "$@"
fi
echo "//GPU info: NVIDIA GeForce RTX 4090 (24564MB)"
OUT_DIR=""
while [ "$#" -gt 0 ]; do
  if [ "$1" = "-o" ]; then
    OUT_DIR="$2"
    shift 2
  elif [ "$1" = "-cache" ]; then
    shift 2
  else
    shift
  fi
done
mkdir -p "$OUT_DIR"
cat > "$OUT_DIR/table.txt" <<'EOF'
# t (s)\tmx ()\tmy ()\tmz ()\tE_total (J)
0\t1.0\t0.0\t0.1\t-1.0e-18
5e-10\t0.7\t0.0\t0.71\t-1.5e-18
1e-9\t0.01\t0.0\t0.9999\t-2.0e-18
EOF
echo "//expect dE0/dE1 : 5.78e-7 (want 0 +/- 1e-6): OK"
echo "//energy_ratio_R : 3.4916015629784036e-07 OK"
echo "//mx_final : 229 OK"
echo "//mx : 2e-18 OK"
sleep 0.08
exit 0
`,
        "utf8",
      );
      chmodSync(fakeMumaxBin, 0o755);

      const harnessVariantScript = `
from pathlib import Path
from fullmagvalid_harness import load_solver_spec, record_fidelity_check, save_study_results

spec = load_solver_spec()
checks = []
record_fidelity_check(checks, check_id="stage2_alpha", label="Stage 2 alpha=0", expected=0.0, observed=0.0, passed=True, source_line=12)
save_study_results(
    out_dir=Path.cwd(),
    spec=spec,
    observables={"dE0_dE1": 2.5e-7, "precision_seen": 32 if spec.get("precision") == "single" else 64},
    series={
        "x_label": "t",
        "x_unit": "s",
        "x": [0.0, 5e-10, 1e-9],
        "channels": {"mz": {"unit": "1", "values": [0.1, 0.71, 0.9998]}},
    },
    fidelity_checks=checks,
    resolved_spec={
        "engine": "fullmag",
        "discretization": "fdm",
        "device": "cpu",
        "precision": "double",
        "execution_mode": "strict",
    },
)
`.trimStart();

      // Create v3 physical study with reference.mx3 + variant override script
      const createRes = await fetch(`${portal.baseUrl}/api/scenarios`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "v3-worker-harness-study",
          title: "v3 Harness & MuMax3 Oracle Worker Test",
          goal: "Verify variant override script execution and MuMax3 Oracle table.txt parsing.",
          mode: "solver_headless",
          target: "fullmag-solver",
          profile: "fullmag-solver-cpu",
          evidence_tier: "legacy_compat",
          source_kind: "mx3",
          entrypoint_source: "raise RuntimeError('Base script must not run when variant override is specified!')\n",
          package_files: {
            "reference.mx3": "SetGridsize(32, 32, 1)\nRun(1e-9)\n",
            "variants/fdm_cpu_fp64.py": harnessVariantScript,
          },
          steps: [{ step_id: "s1", action: "Run study" }],
          assertions: [
            { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
            {
              assertion_id: "a2",
              step_id: "s1",
              kind: "numeric.close",
              actual: { artifact: "observables.json", field: "dE0_dE1" },
              reference: { field: "dE0_dE1" },
              expected_value: 0,
              atol: 1e-6,
              rtol: 0,
              unit: "1",
            },
          ],
        }),
      });
      assert.equal(createRes.status, 201);

      // 1. Enqueue Fullmag variant run using variants/fdm_cpu_fp64.py
      const runFullmagRes = await fetch(`${portal.baseUrl}/api/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "v3-worker-harness-study",
          environment_id: "env-solver-cpu",
          requested_solver_spec: {
            engine: "fullmag",
            discretization: "fdm",
            device: "cpu",
            precision: "double",
            script_path: "variants/fdm_cpu_fp64.py",
          },
        }),
      });
      assert.equal(runFullmagRes.status, 202);
      const runFullmag = (await runFullmagRes.json()) as { lab_run_id: string };

      // 2. Enqueue MuMax3 Oracle run
      const runMumaxRes = await fetch(`${portal.baseUrl}/api/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "v3-worker-harness-study",
          requested_solver_spec: {
            engine: "mumax3",
            discretization: "fdm",
            device: "gpu",
            precision: "single",
            script_path: "reference.mx3",
          },
        }),
      });
      assert.equal(runMumaxRes.status, 202);
      const runMumax = (await runMumaxRes.json()) as { lab_run_id: string };

      const adapterWithMockMumax = new ProcessSolverTargetAdapter({
        samplePeriodMs: 40,
        gpuProbe: async () => ({
          sample: {
            deviceId: "GPU-MOCK-4090",
            driverVersion: "560.35",
            gpuUtilPct: 85,
            vramUsedBytes: 512 * 1024 * 1024,
            exclusive: true,
          },
        }),
        mumax3: { mumax3Bin: fakeMumaxBin, dockerImage: null, pythonBin: fakeMumaxBin },
      });
      const loop = createSolverRunnerLoop({
        baseUrl: portal.baseUrl,
        workerId: "runner-solver-v3",
        workerToken: "secret-v3-worker-token",
        capabilities: ["python3", "cpu", "gpu", "mumax3", "nvidia-telemetry"],
        gpuDevices: [{ uuid: "GPU-MOCK-4090", model: "NVIDIA GeForce RTX 4090", index: 0 }],
        adapter: adapterWithMockMumax,
      });

      assert.equal(await loop.runOnce(), true);
      assert.equal(await loop.runOnce(), true);
      assert.equal(await loop.runOnce(), false);

      // Verify Fullmag variant run succeeded via variant override + harness
      const fmRes = await fetch(`${portal.baseUrl}/api/runs/${runFullmag.lab_run_id}`);
      const { run: fmRun } = (await fmRes.json()) as { run: LabRunRecord };
      assert.equal(fmRun.verdict, "passed");
      assert.equal(fmRun.fidelity_status, "verified");
      assert.equal(fmRun.resolved_solver_spec?.precision, "double");

      // Verify MuMax3 Oracle run parsed table.txt + expect() into series.json + observables.json
      const mxRes = await fetch(`${portal.baseUrl}/api/runs/${runMumax.lab_run_id}`);
      const { run: mxRun } = (await mxRes.json()) as { run: LabRunRecord };
      assert.equal(mxRun.verdict, "passed");
      assert.equal(mxRun.resolved_solver_spec?.engine, "mumax3");
      assert.equal(mxRun.confirmed_gpu_uuid, "GPU-MOCK-4090");
      assert.equal(mxRun.fidelity_checks?.find(c => c.check_id === "mumax3_compute_gpu")?.passed, true);
      assert.match(mxRun.resolved_solver_spec?.oracle_version ?? "", /mumax3/);
      const mxObsRes = await fetch(
        `${portal.baseUrl}/api/attempts/${mxRun.attempts[0]!.attempt_id}/artifacts/observables.json`,
      );
      assert.equal(mxObsRes.status, 200);
      const mxObs = (await mxObsRes.json()) as Record<string, number>;
      assert.equal(mxObs.mx_final, 0.01);
      assert.equal(mxObs.mx, 0.01);
      assert.equal(mxObs["expect:mx_final"], 229);
      assert.equal(mxObs["expect:mx"], 2e-18);
      assert.ok(Math.abs((mxObs.dE0_dE1 ?? 0) - 5.78e-7) < 1e-12);
      assert.ok(Math.abs((mxObs.energy_ratio_R ?? 0) - 3.4916015629784036e-7) < 1e-14);

      // 3. Verify fail-closed missing_oracle_capability when MuMax3 binary & docker image are absent
      const runMissingRes = await fetch(`${portal.baseUrl}/api/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "v3-worker-harness-study",
          force_rerun: true,
          requested_solver_spec: {
            engine: "mumax3",
            discretization: "fdm",
            device: "gpu",
            precision: "single",
            script_path: "reference.mx3",
            oracle_cache_policy: "force_rerun",
          },
        }),
      });
      assert.equal(runMissingRes.status, 202);
      const runMissing = (await runMissingRes.json()) as { lab_run_id: string };

      const noMumaxAdapter = new ProcessSolverTargetAdapter({
        samplePeriodMs: 40,
        mumax3: { mumax3Bin: null, dockerImage: null },
      });
      const noMumaxLoop = createSolverRunnerLoop({
        baseUrl: portal.baseUrl,
        workerId: "runner-solver-v3",
        workerToken: "secret-v3-worker-token",
        capabilities: ["python3", "cpu", "gpu", "mumax3"],
        gpuDevices: [{ uuid: "GPU-MOCK-4090", model: "NVIDIA GeForce RTX 4090", index: 0 }],
        adapter: noMumaxAdapter,
      });
      assert.equal(await noMumaxLoop.runOnce(), true);

      const missingRes = await fetch(`${portal.baseUrl}/api/runs/${runMissing.lab_run_id}`);
      const { run: missingRun } = (await missingRes.json()) as { run: LabRunRecord };
      assert.equal(missingRun.execution_status, "unsupported_combination");
      assert.equal(missingRun.verdict, "incomplete");
    } finally {
      rmSync(fakeBinDir, { recursive: true, force: true });
      await portal.stop();
    }
  });

  it("blocks symlink exfiltration & symlink loops in outputDir, fails closed on missing/invalid script_path, scales SI units in harness, and refuses fidelity_status='verified' on failed MuMax3 runs", async () => {
    const portal = await startPortal("secret-hardening-token", "runner-solver-hardened");
    const scratchDir = mkdtempSync(path.join(os.tmpdir(), "testlab-hardening-"));
    try {
      // 1. Direct SI unit scaling & non-fabricated resolved_solver_spec check in fullmagvalid_harness.py
      const harnessDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../python");
      const harnessCheckPy = `
import json, math, os, sys, tempfile
from pathlib import Path
sys.path.insert(0, ${JSON.stringify(harnessDir)})
from fullmagvalid_harness import _parse_optional_float, load_solver_spec, save_study_results

cases = [
    ("500fs", 5e-13),
    ("1ps", 1e-12),
    ("10 ns", 1e-8),
    ("2.5us", 2.5e-6),
    ("2.5\\u00b5s", 2.5e-6),
    ("4ms", 4e-3),
    ("1.5s", 1.5),
    ("4nm", 4e-9),
    ("2um", 2e-6),
    ("2\\u00b5m", 2e-6),
    ("3mm", 3e-3),
    ("0.5m", 0.5),
    ("2.4GHz", 2.4e9),
    ("500MHz", 5e8),
    ("10kHz", 1e4),
    ("100mT", 0.1),
    ("50uT", 5e-5),
    ("1.2T", 1.2),
    ("16", 16.0),
]
for raw, expected in cases:
    got = _parse_optional_float(raw)
    assert got is not None and math.isclose(got, expected, rel_tol=1e-12, abs_tol=0.0), (raw, got, expected)
assert _parse_optional_float("500fs") < _parse_optional_float("1ps")
assert _parse_optional_float("10bogus") is None
assert _parse_optional_float("nan") is None

with tempfile.TemporaryDirectory() as td:
    exec_path = save_study_results(
        out_dir=td,
        spec={"engine": "fullmag", "discretization": "fdm", "device": "gpu", "precision": "single"},
        observables={"x": 1.0},
    )
    payload = json.loads(exec_path.read_text(encoding="utf-8"))
    assert payload["resolved_solver_spec"] is None, payload
    assert payload["resolved_lane"] is None, payload
    assert payload["provenance_verified"] is False, payload

print("HARNESS_OK")
`;
      const harnessOut = execFileSync(process.env.TESTLAB_PYTHON_BIN ?? "python3", ["-B", "-c", harnessCheckPy], {
        encoding: "utf8",
      });
      assert.match(harnessOut, /HARNESS_OK/);

      // 1b. Pure canonical fm.study(...) script (ZERO fullmagvalid_harness import!) auto-executed by supervisor
      const canonicalSupervisorPy = `
import json, os, sys, tempfile, types
from pathlib import Path
sys.path.insert(0, ${JSON.stringify(harnessDir)})
from fullmagvalid_harness import run_script_under_supervisor

# Lightweight stub of fullmag + fullmag.world mimicking StudyBuilder capture & Simulation.run
captured = []
class _Step:
    def __init__(self, t, e_total, mx, my, mz):
        self.time = t
        self.e_total = e_total
        self.e_ani = e_total
        self.mx = mx
        self.my = my
        self.mz = mz

class _Res:
    def __init__(self, steps, precision="double", device=None, output_dir=None, run_id=None, final_m=None):
        self.status = "completed"
        self.steps = steps
        self.precision = precision
        if device is not None:
            self.device = device
        self.mode = "strict"
        self.output_dir = output_dir
        if run_id is not None:
            self.run_id = run_id
        self.final_magnetization = final_m

class _RuntimeSelectionStub:
    def __init__(self, backend_target="fdm", device_target="cpu", gpu_count=0, execution_precision="double", execution_mode="strict"):
        self.backend_target = backend_target
        self.device_target = device_target
        self.gpu_count = gpu_count
        self.execution_precision = execution_precision
        self.execution_mode = execution_mode
    def device(self, index):
        raise RuntimeError("method .device(index) must never be misread as an attribute")
    def engine(self, backend):
        return _RuntimeSelectionStub(backend, self.device_target, self.gpu_count, self.execution_precision, self.execution_mode)
    def cpu(self):
        return _RuntimeSelectionStub(self.backend_target, "cpu", 0, self.execution_precision, self.execution_mode)
    def gpu(self, count=1):
        return _RuntimeSelectionStub(self.backend_target, "gpu", count, self.execution_precision, self.execution_mode)

class _Sim:
    executed_device_override = None
    missing_execution_stages = set()
    def __init__(self, prob):
        self.prob = prob
    def run(self, until=None, output_dir=None):
        out_p = Path(output_dir) if output_dir else None
        dev_actual = _Sim.executed_device_override or (
            "gpu" if getattr(self.prob.runtime, "device_target", "cpu") in ("gpu", "cuda") else "cpu"
        )
        if out_p is not None:
            out_p.mkdir(parents=True, exist_ok=True)
            resolved = {"run_id": "py-native-123456-1", "output_dir": str(out_p.resolve()), "data_format": "zarr"}
            (out_p / "output-storage.json").write_text(json.dumps({
                "schema": "fullmag.output_storage.resolved.v1",
                "state": "succeeded",
                "resolved": resolved,
            }), encoding="utf-8")
            (out_p / "metadata.json").write_text(json.dumps({
                "status": "completed",
                "problem_meta": {"runtime_metadata": {"resolved_output_storage": resolved}},
                "execution_provenance": {
                    "execution_engine": "cuda_fdm" if dev_actual == "gpu" else "cpu_reference",
                    "precision": self.prob.runtime.execution_precision,
                    "execution_resolution": {
                        "fallback_occurred": False,
                        "resolved_execution": {
                            "backend": "fdm",
                            "device": dev_actual,
                            "precision": self.prob.runtime.execution_precision,
                            "mode": "strict",
                        },
                    },
                }
            }), encoding="utf-8")
        missing = out_p is not None and out_p.name in _Sim.missing_execution_stages
        if missing:
            (out_p / "metadata.json").write_text("{}", encoding="utf-8")
        precision = None if missing else "double"
        alpha = self.prob.magnets[0].material.alpha
        if alpha > 0.5:
            return _Res([_Step(0.0, -1.0, 0.99, 0.0, 0.1), _Step(until or 1e-9, -2.0, 0.0, 0.0, 1.0)], precision=precision, output_dir=str(out_p) if out_p else None)
        return _Res([_Step(0.0, -1.0, 0.99, 0.0, 0.1), _Step(until or 1e-9, -1.0 - 1e-8, 0.99, 0.0, 0.1)], precision=precision, output_dir=str(out_p) if out_p else None)

class _Study:
    def __init__(self):
        self._alpha = 1.0
        self._dev = "cpu"
        self._prec = "double"
        self.stages = self
    def engine(self, e): return self
    def device(self, d, precision="double"):
        self._dev = d
        self._prec = precision
        return self
    def mode(self, m): return self
    def add_run(self, until, stage_id=None):
        mat = types.SimpleNamespace(alpha=self._alpha)
        mag = types.SimpleNamespace(material=mat, m0=types.SimpleNamespace(value=(0.99, 0.0, 0.1)))
        rt = _RuntimeSelectionStub("fdm", self._dev, 1 if self._dev == "gpu" else 0, self._prec, "strict")
        prob = types.SimpleNamespace(magnets=[mag], runtime=rt)
        captured.append(types.SimpleNamespace(stage_id=stage_id, problem=prob, default_until_seconds=until, action=None, magnetization_assignments=("reset",)))

fm_mod = types.ModuleType("fullmag")
world_mod = types.ModuleType("fullmag.world")
fm_mod.Simulation = _Sim
fm_mod.study = lambda name: _Study()
world_mod.begin_script_capture = lambda p: captured.clear()
world_mod.capture_workspace_problem = lambda: None
world_mod.capture_declared_stages = lambda: list(captured)
world_mod.finish_script_capture = lambda: []
sys.modules["fullmag"] = fm_mod
sys.modules["fullmag.world"] = world_mod

with tempfile.TemporaryDirectory() as td:
    script_file = Path(td) / "scenario.py"
    script_file.write_text(
        "import fullmag as fm\\n"
        "study = fm.study('canonical_anisenergy')\\n"
        "study.engine('fdm')\\n"
        "study.device('cpu', precision='double')\\n"
        "study.mode('strict')\\n"
        "study.stages.add_run(1e-9, stage_id='stage_1')\\n"
        "study._alpha = 0.0\\n"
        "study.stages.add_run(1e-9, stage_id='stage_2')\\n",
        encoding="utf-8",
    )
    out_dir = Path(td) / "out"
    os.environ["TESTLAB_TARGET_EXECUTION_ID"] = "exec_should_be_replaced_by_native_run_id"
    os.environ["FULLMAGVALID_SOLVER_SPEC_JSON"] = json.dumps({
        "engine": "fullmag", "discretization": "fdm", "device": "cpu", "precision": "double"
    })
    run_script_under_supervisor(script_file, out_dir)
    obs = json.loads((out_dir / "observables.json").read_text(encoding="utf-8"))
    ser = json.loads((out_dir / "series.json").read_text(encoding="utf-8"))
    exe = json.loads((out_dir / "fullmag_execution.json").read_text(encoding="utf-8"))
    assert obs["stages_executed"] == 2, obs
    # Generic runs have no energy-ratio requirement or independent protocol evidence.
    assert "energy_ratio_R" not in obs, obs
    assert len(ser["stage_boundaries"]) == 2, ser
    assert len(ser["x"]) >= 3 and "e_total" in ser["channels"], ser
    assert exe["provenance_verified"] is True, exe
    assert exe["resolved_lane"] == "fdm_cpu", exe
    assert exe["fidelity_status"] == "not_applicable", exe
    # Regression B: Native solver run_id from output-storage.json MUST propagate as target_execution_id & run_id!
    assert exe["target_execution_id"] == "py-native-123456-1", exe
    assert exe["run_id"] == "py-native-123456-1", exe

    # Regression C: CPU model MUST fail closed when spec requests GPU!
    os.environ["FULLMAGVALID_SOLVER_SPEC_JSON"] = json.dumps({
        "engine": "fullmag", "discretization": "fdm", "device": "gpu", "precision": "double"
    })
    failed_cpu_vs_gpu = False
    try:
        run_script_under_supervisor(script_file, Path(td) / "out_mismatch")
    except RuntimeError as exc:
        failed_cpu_vs_gpu = "Device fallback/mismatch" in str(exc)
    assert failed_cpu_vs_gpu, "Expected RuntimeError when CPU model runs under GPU spec"

    # Regression D: GPU model with silent CPU execution in metadata.json MUST fail closed!
    gpu_script = Path(td) / "gpu_scenario.py"
    gpu_script.write_text(
        "import fullmag as fm\\n"
        "study = fm.study('gpu_check')\\n"
        "study.engine('fdm')\\n"
        "study.device('gpu', precision='double')\\n"
        "study.mode('strict')\\n"
        "study.stages.add_run(1e-9, stage_id='stage_1')\\n",
        encoding="utf-8",
    )
    _Sim.executed_device_override = "cpu"
    failed_silent_fallback = False
    try:
        run_script_under_supervisor(gpu_script, Path(td) / "out_silent_fallback")
    except RuntimeError as exc:
        failed_silent_fallback = "Device fallback/mismatch" in str(exc)
    finally:
        _Sim.executed_device_override = None
    assert failed_silent_fallback, "Expected RuntimeError when metadata.json proves CPU fallback for GPU request"

    # A run ID and successful steps identify a run, not its execution configuration.
    _Sim.missing_execution_stages = {"stage_1", "stage_0000"}
    try:
        out_missing = Path(td) / "out_missing"
        run_script_under_supervisor(gpu_script, out_missing)
        exe_missing = json.loads((out_missing / "fullmag_execution.json").read_text(encoding="utf-8"))
        assert exe_missing["run_id"] == "py-native-123456-1", exe_missing
        assert exe_missing["resolved_solver_spec"] is None, exe_missing
        assert exe_missing["provenance_verified"] is False, exe_missing

        # A later stage with complete native metadata cannot attest the first stage.
        gpu_two_stages = Path(td) / "gpu_two_stages.py"
        gpu_two_stages.write_text(
            gpu_script.read_text(encoding="utf-8")
            + "study.stages.add_run(1e-9, stage_id='stage_2')\\n",
            encoding="utf-8",
        )
        out_partial = Path(td) / "out_partial"
        run_script_under_supervisor(gpu_two_stages, out_partial)
        exe_partial = json.loads((out_partial / "fullmag_execution.json").read_text(encoding="utf-8"))
        assert exe_partial["run_id"] == "py-native-123456-1", exe_partial
        assert exe_partial["resolved_solver_spec"] is None, exe_partial
        assert exe_partial["provenance_verified"] is False, exe_partial
    finally:
        _Sim.missing_execution_stages = set()

    # Regression E: Direct run without FULLMAGVALID_SOLVER_SPEC_JSON (device='auto', no variant selection) succeeds cleanly!
    os.environ.pop("FULLMAGVALID_SOLVER_SPEC_JSON", None)
    os.environ["TESTLAB_REQUESTED_PROFILE"] = "fullmag-solver-gpu"
    os.environ["TESTLAB_REQUESTED_LANE"] = "auto"
    auto_script = Path(td) / "auto_scenario.py"
    auto_script.write_text(
        "import fullmag as fm\\n"
        "study = fm.study('anis_direct')\\n"
        "study.engine('fdm')\\n"
        "study.device('auto', precision='double')\\n"
        "study.mode('strict')\\n"
        "study.stages.add_run(1e-9, stage_id='stage_1')\\n",
        encoding="utf-8",
    )
    _Sim.executed_device_override = "gpu"
    try:
        out_direct = Path(td) / "out_direct"
        run_script_under_supervisor(auto_script, out_direct)
        exe_direct = json.loads((out_direct / "fullmag_execution.json").read_text(encoding="utf-8"))
        assert exe_direct["resolved_lane"] == "fdm_gpu", exe_direct
        assert exe_direct["target_execution_id"] == "py-native-123456-1", exe_direct
    finally:
        _Sim.executed_device_override = None

# 1c. Companion observables.py discovery (including nested variants/*.py via TESTLAB_PACKAGE_DIR)
#     and symlink rejection
with tempfile.TemporaryDirectory() as td:
    pkg_dir = Path(td) / "pkg"
    variants_dir = pkg_dir / "variants"
    variants_dir.mkdir(parents=True)
    variant_script = variants_dir / "fdm-cpu-fp64.py"
    variant_script.write_text(
        "import fullmag as fm\\n"
        "NX = 32\\n"
        "study = fm.study('companion_obs_study')\\n"
        "study.engine('fdm')\\n"
        "study.device('cpu', precision='double')\\n"
        "study.mode('strict')\\n"
        "study.stages.add_run(1e-9, stage_id='stage_1')\\n",
        encoding="utf-8",
    )
    (pkg_dir / "observables.py").write_text(
        "def compute_observables(results, script_globals=None):\\n"
        "    nx = int((script_globals or {}).get('NX', 0))\\n"
        "    return {'observables': {'custom_nx': nx, 'stage_count': len(results)}}\\n",
        encoding="utf-8",
    )
    out_dir = Path(td) / "out_companion"
    os.environ["TESTLAB_PACKAGE_DIR"] = str(pkg_dir)
    os.environ["FULLMAGVALID_SOLVER_SPEC_JSON"] = json.dumps({
        "engine": "fullmag", "discretization": "fdm", "device": "cpu", "precision": "double"
    })
    run_script_under_supervisor(variant_script, out_dir)
    obs = json.loads((out_dir / "observables.json").read_text(encoding="utf-8"))
    assert obs["custom_nx"] == 32, obs
    assert obs["stage_count"] == 1, obs

    # Symlinked observables.py pointing outside package must be ignored (fail-closed)
    outside = Path(td) / "evil.py"
    outside.write_text("def compute_observables(r): return {'pwned': 1}\\n", encoding="utf-8")
    sym_dir = Path(td) / "sym_pkg"
    sym_dir.mkdir()
    (sym_dir / "scenario.py").write_text(
        "import fullmag as fm\\n"
        "study = fm.study('symlink_guard')\\n"
        "study.stages.add_run(1e-9, stage_id='stage_1')\\n",
        encoding="utf-8",
    )
    os.symlink(str(outside), str(sym_dir / "observables.py"))
    os.environ["TESTLAB_PACKAGE_DIR"] = str(sym_dir)
    out_sym = Path(td) / "out_sym"
    run_script_under_supervisor(sym_dir / "scenario.py", out_sym)
    obs_sym = json.loads((out_sym / "observables.json").read_text(encoding="utf-8"))
    assert "pwned" not in obs_sym, obs_sym
    os.environ.pop("TESTLAB_PACKAGE_DIR", None)

print("CANONICAL_SUPERVISOR_OK")
`;
      const canonOut = execFileSync(process.env.TESTLAB_PYTHON_BIN ?? "python3", ["-B", "-c", canonicalSupervisorPy], {
        encoding: "utf8",
      });
      assert.match(canonOut, /CANONICAL_SUPERVISOR_OK/);

      // 2. Symlink exfiltration + symlink-loop DoS defense in outputDir
      const outsideSecretPath = path.join(scratchDir, "host_secret.txt");
      writeFileSync(outsideSecretPath, "TOP_SECRET_DO_NOT_EXFILTRATE\n", "utf8");

      const symlinkScript = `
import json, os
from pathlib import Path

out_dir = Path(os.environ["TESTLAB_OUTPUT_DIR"])
(out_dir / "result_summary.json").write_text(json.dumps({"unit": "1", "val": 1.0}), encoding="utf-8")
os.symlink(${JSON.stringify(outsideSecretPath)}, out_dir / "exfil_secret.txt")
os.symlink(str(out_dir), out_dir / "loop_dir")
`.trimStart();

      const symScenRes = await fetch(`${portal.baseUrl}/api/scenarios`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "hardening-symlink-guard",
          title: "Symlink guard test",
          goal: "Verify outputDir symlinks and symlink loops are skipped without exfiltration.",
          mode: "solver_headless",
          profile: "solver-cpu-default",
          entrypoint_source: symlinkScript,
          steps: [{ step_id: "s1", action: "Run script creating symlinks in outputDir" }],
          assertions: [
            { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
            {
              assertion_id: "a2",
              step_id: "s1",
              kind: "numeric.close",
              actual: { artifact: "result_summary.json", field: "val" },
              reference: { field: "val" },
              expected_value: 1.0,
              atol: 1e-6,
              rtol: 0,
              unit: "1",
            },
          ],
        }),
      });
      assert.equal(symScenRes.status, 201);

      const symRunRes = await fetch(`${portal.baseUrl}/api/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ scenario_id: "hardening-symlink-guard" }),
      });
      assert.equal(symRunRes.status, 202);
      const symRunEnq = (await symRunRes.json()) as { lab_run_id: string; attempt_id: string };

      // 3. Fail-closed missing & invalid script_path (must NOT fall back to scenario.py / reference.mx3)
      const failClosedScenRes = await fetch(`${portal.baseUrl}/api/scenarios`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "hardening-script-path-guard",
          title: "Fail-closed script_path guard",
          goal: "Ensure missing or traversal script_path never silently runs scenario.py or reference.mx3.",
          mode: "solver_headless",
          target: "fullmag-solver",
          profile: "fullmag-solver-cpu",
          evidence_tier: "legacy_compat",
          source_kind: "mx3",
          entrypoint_source: `
import json, os
from pathlib import Path
(Path(os.environ["TESTLAB_OUTPUT_DIR"]) / "fallback_marker.txt").write_text("SHOULD_NOT_RUN", encoding="utf-8")
`.trimStart(),
          package_files: {
            "reference.mx3": "SetGridsize(8, 8, 1)\nRun(1e-10)\n",
          },
          steps: [{ step_id: "s1", action: "Run variant" }],
          assertions: [
            { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
            {
              assertion_id: "a2",
              step_id: "s1",
              kind: "numeric.close",
              actual: { artifact: "result_summary.json", field: "val" },
              reference: { field: "val" },
              expected_value: 1.0,
              atol: 1e-6,
              rtol: 0,
              unit: "1",
            },
          ],
        }),
      });
      assert.equal(failClosedScenRes.status, 201);

      const missingVariantEnqRes = await fetch(`${portal.baseUrl}/api/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "hardening-script-path-guard",
          environment_id: "env-solver-cpu",
          requested_solver_spec: {
            engine: "fullmag",
            discretization: "fdm",
            device: "cpu",
            precision: "double",
            script_path: "variants/does_not_exist.py",
          },
        }),
      });
      assert.equal(missingVariantEnqRes.status, 202);
      const missingVariantEnq = (await missingVariantEnqRes.json()) as { lab_run_id: string };

      const missingMx3EnqRes = await fetch(`${portal.baseUrl}/api/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "hardening-script-path-guard",
          requested_solver_spec: {
            engine: "mumax3",
            discretization: "fdm",
            device: "gpu",
            precision: "single",
            script_path: "variants/missing_oracle.mx3",
            oracle_cache_policy: "force_rerun",
          },
        }),
      });
      assert.equal(missingMx3EnqRes.status, 202);
      const missingMx3Enq = (await missingMx3EnqRes.json()) as { lab_run_id: string };

      const traversalMx3EnqRes = await fetch(`${portal.baseUrl}/api/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "hardening-script-path-guard",
          requested_solver_spec: {
            engine: "mumax3",
            discretization: "fdm",
            device: "gpu",
            precision: "single",
            script_path: "../escape.mx3",
            oracle_cache_policy: "force_rerun",
          },
        }),
      });
      assert.ok(traversalMx3EnqRes.status === 202 || traversalMx3EnqRes.status === 400);
      const traversalMx3Enq =
        traversalMx3EnqRes.status === 202
          ? ((await traversalMx3EnqRes.json()) as { lab_run_id: string })
          : null;

      // 4. Failed MuMax3 run (exit 1, no expect lines) must NEVER emit fidelity_status="verified"
      const failingMumaxBin = path.join(scratchDir, "mumax3-fail");
      writeFileSync(
        failingMumaxBin,
        `#!/bin/sh
if [ "$1" = "-v" ]; then
  echo "mumax3 3.10_failmock"
  exit 0
fi
if [ "$1" = "-I" ]; then
  shift 3
  echo '[{"uuid":"GPU-HARDEN","name":"NVIDIA GeForce RTX 4090"}]' >&3
  exec 3>&-
  exec "$@"
fi
echo "syntax error in study_oracle.mx3" >&2
exit 1
`,
        "utf8",
      );
      chmodSync(failingMumaxBin, 0o755);

      const failedMx3EnqRes = await fetch(`${portal.baseUrl}/api/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "hardening-script-path-guard",
          force_rerun: true,
          requested_solver_spec: {
            engine: "mumax3",
            discretization: "fdm",
            device: "gpu",
            precision: "single",
            script_path: "reference.mx3",
            oracle_cache_policy: "force_rerun",
          },
        }),
      });
      assert.equal(failedMx3EnqRes.status, 202);
      const failedMx3Enq = (await failedMx3EnqRes.json()) as { lab_run_id: string; attempt_id: string };

      const hardenedAdapter = new ProcessSolverTargetAdapter({
        samplePeriodMs: 40,
        gpuProbe: async () => ({
          sample: {
            deviceId: "GPU-HARDEN",
            driverVersion: "560.35",
            gpuUtilPct: 40,
            vramUsedBytes: 256 * 1024 * 1024,
            exclusive: true,
          },
        }),
        mumax3: { mumax3Bin: failingMumaxBin, dockerImage: null, pythonBin: failingMumaxBin },
      });
      const hardenedLoop = createSolverRunnerLoop({
        baseUrl: portal.baseUrl,
        workerId: "runner-solver-hardened",
        workerToken: "secret-hardening-token",
        capabilities: ["python3", "cpu", "gpu", "mumax3", "nvidia-telemetry"],
        gpuDevices: [{ uuid: "GPU-HARDEN", model: "NVIDIA GeForce RTX 4090", index: 0 }],
        adapter: hardenedAdapter,
      });

      let processed = 0;
      while (await hardenedLoop.runOnce()) {
        processed += 1;
      }
      assert.equal(processed, traversalMx3Enq ? 5 : 4);

      // Assert symlink test: result_summary.json uploaded, exfil_secret.txt absent
      const symRunResGet = await fetch(`${portal.baseUrl}/api/runs/${symRunEnq.lab_run_id}`);
      const { run: symRun } = (await symRunResGet.json()) as { run: LabRunRecord };
      assert.equal(symRun.verdict, "passed");
      const uploadedPaths = (symRun.attempts[0]?.artifacts ?? []).map((a) => a.relative_path);
      assert.ok(uploadedPaths.includes("result_summary.json"));
      assert.ok(!uploadedPaths.includes("exfil_secret.txt"));
      assert.ok(!uploadedPaths.some((p) => p.includes("loop_dir")));

      // Assert missing variant script_path failed closed without executing scenario.py
      const missingVarGet = await fetch(`${portal.baseUrl}/api/runs/${missingVariantEnq.lab_run_id}`);
      const { run: missingVarRun } = (await missingVarGet.json()) as { run: LabRunRecord };
      assert.equal(missingVarRun.verdict, "failed");
      const missingVarArtifacts = (missingVarRun.attempts[0]?.artifacts ?? []).map((a) => a.relative_path);
      assert.ok(!missingVarArtifacts.includes("fallback_marker.txt"));

      // Assert missing MuMax3 script_path failed closed without executing reference.mx3
      const missingMx3Get = await fetch(`${portal.baseUrl}/api/runs/${missingMx3Enq.lab_run_id}`);
      const { run: missingMx3Run } = (await missingMx3Get.json()) as { run: LabRunRecord };
      assert.notEqual(missingMx3Run.verdict, "passed");
      assert.equal(missingMx3Run.attempts[0]?.target_execution_id, null);

      // Assert invalid traversal MuMax3 script_path (if accepted at enqueue) failed closed without executing reference.mx3
      if (traversalMx3Enq) {
        const travMx3Get = await fetch(`${portal.baseUrl}/api/runs/${traversalMx3Enq.lab_run_id}`);
        const { run: travMx3Run } = (await travMx3Get.json()) as { run: LabRunRecord };
        assert.notEqual(travMx3Run.verdict, "passed");
        assert.equal(travMx3Run.attempts[0]?.target_execution_id, null);
      }

      // Assert failed MuMax3 run NEVER reports fidelity_status === "verified"
      const failedMx3Get = await fetch(`${portal.baseUrl}/api/runs/${failedMx3Enq.lab_run_id}`);
      const { run: failedMx3Run } = (await failedMx3Get.json()) as { run: LabRunRecord };
      assert.equal(failedMx3Run.verdict, "failed");
      assert.notEqual(failedMx3Run.fidelity_status, "verified");
      assert.equal(failedMx3Run.fidelity_status, "not_applicable");
      const oracleExecArt = await fetch(
        `${portal.baseUrl}/api/attempts/${failedMx3Enq.attempt_id}/artifacts/oracle_execution.json`,
      );
      assert.equal(oracleExecArt.status, 200);
      const oracleExecBody = (await oracleExecArt.json()) as { fidelity_status: string };
      assert.equal(oracleExecBody.fidelity_status, "not_applicable");
    } finally {
      rmSync(scratchDir, { recursive: true, force: true });
      await portal.stop();
    }
  });

  it("executes 2 GPU attempts concurrently inside one WorkerRunnerLoop on distinct UUIDs, starts 3rd (MuMax3 Docker --gpus device=<uuid>) only after release, and isolates per-GPU telemetry", async () => {
    const portal = await startPortal("secret-multigpu-token", "runner-solver-dual");
    const scratchDir = mkdtempSync(path.join(os.tmpdir(), "testlab-multigpu-"));
    try {
      // Fake docker binary that records exact --gpus argument and generates table.txt in mounted /work dir.
      const fakeDockerBin = path.join(scratchDir, "docker");
      const dockerArgsFile = path.join(scratchDir, "docker_args.txt");
      const timelineFile = path.join(scratchDir, "timeline.jsonl");
      writeFileSync(
        fakeDockerBin,
        `#!/bin/sh
if [ "$1" = "rm" ]; then
  exit 0
fi
if [ "$1" = "top" ]; then
  echo PID
  echo 9851
  exit 0
fi
if [ "$1" = "--query-compute-apps=pid,gpu_uuid" ]; then
  awk '{ for (i=1; i<=NF; i++) if ($i ~ /^device=/) print "9851, " substr($i, 8) }' ${JSON.stringify(dockerArgsFile)}
  exit 0
fi
printf '%s\\n' "$*" > ${JSON.stringify(dockerArgsFile)}
HOST_OUT=""
PREV=""
for arg in "$@"; do
  if [ "$PREV" = "-v" ]; then
    HOST_OUT=$(printf '%s' "$arg" | cut -d: -f1)
  fi
  PREV="$arg"
done
START_MS=$(python3 -c 'import time; print(int(time.time()*1000))')
sleep 0.15
END_MS=$(python3 -c 'import time; print(int(time.time()*1000))')
printf '{"job":"mumax3","start_ms":%s,"end_ms":%s}\\n' "$START_MS" "$END_MS" >> ${JSON.stringify(timelineFile)}
mkdir -p "$HOST_OUT/study_oracle.out"
cat > "$HOST_OUT/study_oracle.out/table.txt" <<'EOF'
# t (s)\tmx ()\tmy ()\tmz ()\tE_total (J)
0\t1.0\t0.0\t0.1\t-1.0e-18
1e-9\t0.0\t0.0\t0.99\t-2.0e-18
EOF
echo "//GPU info: NVIDIA GeForce RTX 4090(24564MB), CUDA Driver 13.1, cc=8.9, using cc=89 PTX"
exit 0
`,
        "utf8",
      );
      chmodSync(fakeDockerBin, 0o755);

      const concurrentPyScript = `
import json, os, time
from pathlib import Path

barrier_dir = Path(${JSON.stringify(scratchDir)}) / "barrier"
barrier_dir.mkdir(parents=True, exist_ok=True)
start_ms = int(time.time() * 1000)
cuda_seen = os.environ.get("CUDA_VISIBLE_DEVICES", "")
alloc_uuid = os.environ.get("TESTLAB_ALLOCATED_GPU_UUID", "")
disc = os.environ.get("FULLMAGVALID_DISCRETIZATION", "fdm")
peer = "fem" if disc == "fdm" else "fdm"
(barrier_dir / f"arrived_{disc}").write_text(cuda_seen, encoding="utf-8")
peer_marker = barrier_dir / f"arrived_{peer}"
saw_peer = False
wait_deadline = time.monotonic() + 8.0
while time.monotonic() < wait_deadline:
    if peer_marker.exists():
        saw_peer = True
        break
    time.sleep(0.05)
time.sleep(0.15)
end_ms = int(time.time() * 1000)
with open(${JSON.stringify(timelineFile)}, "a", encoding="utf-8") as fh:
    fh.write(json.dumps({"job": disc, "cuda_seen": cuda_seen, "alloc_uuid": alloc_uuid, "saw_peer": saw_peer, "start_ms": start_ms, "end_ms": end_ms}) + "\\n")
out_dir = Path(os.environ["TESTLAB_OUTPUT_DIR"])
(out_dir / "cuda_seen.txt").write_text(cuda_seen, encoding="utf-8")
(out_dir / "observables.json").write_text(json.dumps({"mz_final": 0.99}), encoding="utf-8")
(out_dir / "fullmag_execution.json").write_text(json.dumps({
    "target_execution_id": f"native_{disc}",
    "run_id": f"native_{disc}",
    "resolved_lane": f"{disc}_gpu",
    "confirmed_gpu_uuid": cuda_seen,
    "confirmed_gpu_model": "NVIDIA GeForce RTX 4090",
    "resolved_solver_spec": {
        "engine": "fullmag",
        "discretization": disc,
        "device": "gpu",
        "precision": "double",
        "gpu_uuid": cuda_seen,
        "gpu_model": "NVIDIA GeForce RTX 4090",
        "host_node_id": os.environ.get("TESTLAB_ALLOCATED_NODE_ID"),
    },
    "fidelity_status": "verified",
    "fidelity_checks": [],
}), encoding="utf-8")
`.trimStart();

      const scenRes = await fetch(`${portal.baseUrl}/api/scenarios`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "multigpu-concurrent-worker-e2e",
          title: "Multi-GPU Concurrent Worker E2E",
          goal: "Verify 2 concurrent GPU runs in 1 worker + 3rd queued until release + per-GPU VRAM.",
          mode: "solver_headless",
          target: "fullmag-solver",
          profile: "fullmag-solver-gpu",
          evidence_tier: "legacy_compat",
          entrypoint_source: concurrentPyScript,
          package_files: { "reference.mx3": "SetGridsize(16,16,1)\nRun(1e-9)\n" },
          steps: [{ step_id: "s1", action: "Run" }],
          assertions: [
            { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
            {
              assertion_id: "a2",
              step_id: "s1",
              kind: "numeric.close",
              actual: { artifact: "observables.json", field: "mz_final" },
              reference: { field: "mz_final" },
              expected_value: 0.99,
              atol: 0.05,
              rtol: 0,
              unit: "1",
            },
          ],
        }),
      });
      assert.equal(scenRes.status, 201);

      const enqueue = async (body: Record<string, unknown>) => {
        const res = await fetch(`${portal.baseUrl}/api/runs`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(body),
        });
        assert.equal(res.status, 202);
        return (await res.json()) as { lab_run_id: string; attempt_id: string };
      };

      const runFdm = await enqueue({
        scenario_id: "multigpu-concurrent-worker-e2e",
        environment_id: "env-solver-gpu",
        requested_profile: "solver-gpu-default",
        force_rerun: true,
        requested_solver_spec: { engine: "fullmag", discretization: "fdm", device: "gpu", precision: "double" },
      });
      const runFem = await enqueue({
        scenario_id: "multigpu-concurrent-worker-e2e",
        environment_id: "env-solver-gpu",
        requested_profile: "solver-gpu-default",
        force_rerun: true,
        requested_solver_spec: { engine: "fullmag", discretization: "fem", device: "gpu", precision: "double" },
      });
      const runMumax = await enqueue({
        scenario_id: "multigpu-concurrent-worker-e2e",
        environment_id: "env-mumax3-oracle",
        requested_profile: "mumax3-cuda-fp32",
        force_rerun: true,
        requested_solver_spec: {
          engine: "mumax3",
          discretization: "fdm",
          device: "gpu",
          precision: "single",
          script_path: "reference.mx3",
          oracle_cache_policy: "force_rerun",
        },
      });

      const dualAdapter = new ProcessSolverTargetAdapter({
        samplePeriodMs: 50,
        // Probe deliberately returns BOTH GPUs with distinct VRAM; collector MUST filter by targetGpuUuid!
        gpuProbe: async () => ({
          samples: [
            {
              deviceId: "GPU-CONC-1111",
              model: "NVIDIA GeForce RTX 4090",
              driverVersion: "560.35",
              gpuUtilPct: 55,
              vramUsedBytes: 1100 * 1024 * 1024,
              exclusive: true,
            },
            {
              deviceId: "GPU-CONC-2222",
              model: "NVIDIA GeForce RTX 4090",
              driverVersion: "560.35",
              gpuUtilPct: 88,
              vramUsedBytes: 3300 * 1024 * 1024,
              exclusive: true,
            },
          ],
        }),
        mumax3: {
          dockerImage: "mumax3-mock:latest",
          dockerBin: fakeDockerBin,
          nvidiaSmiBin: fakeDockerBin,
          mumax3Bin: null,
        },
      });

      const dualLoop = createSolverRunnerLoop({
        baseUrl: portal.baseUrl,
        workerId: "runner-solver-dual",
        workerToken: "secret-multigpu-token",
        nodeId: "ws-dual-e2e",
        capabilities: ["python3", "cpu", "gpu", "mumax3", "nvidia-telemetry", "docker-isolated"],
        gpuDevices: [
          { uuid: "GPU-CONC-1111", model: "NVIDIA GeForce RTX 4090", index: 0, vram_total_mb: 24564 },
          { uuid: "GPU-CONC-2222", model: "NVIDIA GeForce RTX 4090", index: 1, vram_total_mb: 24564 },
        ],
        pollIntervalMs: 100,
        adapter: dualAdapter,
      });

      const loopPromise = dualLoop.start();
      const deadline = Date.now() + 90_000;
      let done = false;
      let lastStates: Array<{ id: string; status: string; verdict: string | null; wait: string | null }> = [];
      while (Date.now() < deadline) {
        const states = await Promise.all(
          [runFdm.lab_run_id, runFem.lab_run_id, runMumax.lab_run_id].map(async (id) => {
            const res = await fetch(`${portal.baseUrl}/api/runs/${id}`);
            const body = (await res.json()) as { run: LabRunRecord };
            return body.run;
          }),
        );
        lastStates = states.map((r) => ({
          id: r.lab_run_id,
          status: r.status,
          verdict: r.verdict,
          wait: r.attempts[0]?.wait_reason ?? null,
        }));
        if (states.every((r) => r.status === "completed" || r.status === "failed")) {
          done = true;
          break;
        }
        await new Promise((r) => setTimeout(r, 250));
      }
      dualLoop.stop();
      await loopPromise;
      assert.equal(done, true, `All 3 GPU runs must finish cleanly; states=${JSON.stringify(lastStates)}`);

      const timeline = (await import("node:fs"))
        .readFileSync(timelineFile, "utf8")
        .trim()
        .split("\n")
        .map(
          (line) =>
            JSON.parse(line) as {
              job: string;
              cuda_seen?: string;
              saw_peer?: boolean;
              start_ms: number;
              end_ms: number;
            },
        );
      assert.equal(timeline.length, 3);
      const tFdm = timeline.find((e) => e.job === "fdm")!;
      const tFem = timeline.find((e) => e.job === "fem")!;
      const tMx = timeline.find((e) => e.job === "mumax3")!;

      // First two overlapped concurrently on distinct GPUs (both observed live peer at barrier)!
      assert.equal(tFdm.saw_peer, true, `FDM did not observe live concurrent FEM peer: ${JSON.stringify(timeline)}`);
      assert.equal(tFem.saw_peer, true, `FEM did not observe live concurrent FDM peer: ${JSON.stringify(timeline)}`);
      assert.ok(
        Math.max(tFdm.start_ms, tFem.start_ms) < Math.min(tFdm.end_ms, tFem.end_ms),
        `Expected concurrent execution of FDM & FEM: ${JSON.stringify(timeline)}`,
      );
      assert.notEqual(tFdm.cuda_seen, tFem.cuda_seen);
      // Third (MuMax3) started ONLY after at least one of the first two completed!
      assert.ok(
        tMx.start_ms >= Math.min(tFdm.end_ms, tFem.end_ms) - 20,
        `Expected 3rd run to wait until GPU released: ${JSON.stringify(timeline)}`,
      );

      // Verify Docker MuMax3 invocation passed --gpus device=<UUID> (NEVER --gpus all)!
      const dockerArgs = (await import("node:fs")).readFileSync(dockerArgsFile, "utf8");
      assert.match(dockerArgs, /--gpus device=GPU-CONC-(?:1111|2222)/);
      assert.doesNotMatch(dockerArgs, /--gpus all/);

      // Verify per-GPU VRAM isolation (1100 MiB on GPU-CONC-1111, 3300 MiB on GPU-CONC-2222, NEVER 4400 MiB!).
      const fdmRes = (await (await fetch(`${portal.baseUrl}/api/attempts/${runFdm.attempt_id}/result`)).json()) as {
        result: CertifiedAttemptResult;
      };
      const femRes = (await (await fetch(`${portal.baseUrl}/api/attempts/${runFem.attempt_id}/result`)).json()) as {
        result: CertifiedAttemptResult;
      };
      const mxRes = (await (await fetch(`${portal.baseUrl}/api/attempts/${runMumax.attempt_id}/result`)).json()) as {
        result: CertifiedAttemptResult;
      };
      assert.equal(fdmRes.result.verdict, "passed");
      assert.equal(femRes.result.verdict, "passed");
      assert.equal(mxRes.result.verdict, "passed");
      assert.equal(fdmRes.result.gpu_uuid, "GPU-CONC-1111");
      assert.equal(fdmRes.result.telemetry_summary?.vram_peak_bytes, 1100 * 1024 * 1024);
      assert.equal(femRes.result.gpu_uuid, "GPU-CONC-2222");
      assert.equal(femRes.result.telemetry_summary?.vram_peak_bytes, 3300 * 1024 * 1024);
      assert.equal(mxRes.result.host_node_id, "ws-dual-e2e");
      assert.ok(mxRes.result.gpu_uuid === "GPU-CONC-1111" || mxRes.result.gpu_uuid === "GPU-CONC-2222");
    } finally {
      rmSync(scratchDir, { recursive: true, force: true });
      await portal.stop();
    }
  });

  it("parseNvidiaSmiGpuList (worker-common & provisioner) preserves identical GPU models by UUID and excludes hidden GPUs", async () => {
    const csv = [
      "0, GPU-aaaa-1111, NVIDIA GeForce RTX 4090, 24564",
      "1, GPU-bbbb-2222, NVIDIA GeForce RTX 4090, 24564",
    ].join("\n");

    const allWorker = parseNvidiaSmiGpuList(csv);
    assert.equal(allWorker.length, 2);
    assert.equal(allWorker[0]!.uuid, "GPU-aaaa-1111");
    assert.equal(allWorker[1]!.uuid, "GPU-bbbb-2222");
    assert.equal(allWorker[0]!.model, "NVIDIA GeForce RTX 4090");
    assert.equal(allWorker[1]!.model, "NVIDIA GeForce RTX 4090");

    assert.deepEqual(
      parseNvidiaSmiGpuList(csv, "GPU-bbbb-2222").map((g) => g.uuid),
      ["GPU-bbbb-2222"],
    );
    assert.deepEqual(
      parseNvidiaSmiGpuList(csv, "1").map((g) => g.uuid),
      ["GPU-bbbb-2222"],
    );
    assert.deepEqual(parseNvidiaSmiGpuList(csv, ""), []);
    assert.deepEqual(parseNvidiaSmiGpuList(csv, "none"), []);
    assert.deepEqual(parseNvidiaSmiGpuList(csv, "NoDevFiles"), []);

    const provPath = path.resolve(
      path.dirname(fileURLToPath(import.meta.url)),
      "../../../adapters/fullmag-provisioner/server.mjs",
    );
    const provMod = (await import(provPath)) as {
      parseNvidiaSmiGpuList: (csvOut: string, filter?: string | null) => Array<{ uuid: string; model: string }>;
      formatGpuDevicesLabel: (devs: Array<{ uuid: string; model: string }>) => string | null;
    };
    const allProv = provMod.parseNvidiaSmiGpuList(csv);
    assert.equal(allProv.length, 2);
    assert.equal(provMod.formatGpuDevicesLabel(allProv), "2× NVIDIA GeForce RTX 4090");
    assert.deepEqual(
      provMod.parseNvidiaSmiGpuList(csv, "GPU-bbbb-2222").map((g) => g.uuid),
      ["GPU-bbbb-2222"],
    );
    assert.deepEqual(provMod.parseNvidiaSmiGpuList(csv, "none"), []);
  });

  it("binds the original MuMax3 ratio without accepting an unrelated label or duplicate", () => {
    const label = "Relative energy non-conservation:";
    const result = "//Relative energy non-conservation: : 5.783828128066662e-07 OK";
    const spoof = "//energy_ratio_R : 0 OK";
    assert.equal(parseExpectOutputs(result, label).observables.energy_ratio_R, 5.783828128066662e-7);
    assert.equal(parseExpectOutputs(spoof, null).observables.energy_ratio_R, undefined);
    assert.equal(parseExpectOutputs(spoof, label).observables.energy_ratio_R, undefined);
    assert.equal(parseExpectOutputs(result + "\n" + result, label).observables.energy_ratio_R, undefined);
  });

  it("parseExpectOutputs handles MuMax3 3.10 expect(), expectv() brackets, spaced labels, named observations, and real failure lines", () => {
    const stdout = [
      "//GPU info: NVIDIA GeForce RTX 4090 (24564MB)",
      "//energy_ratio_R : 3.4916e-07 OK",
      "//m[0] : 0.59293 OK",
      "//m[1] : 0.63278 OK",
      "//m[2] : -0.08152 OK",
      "//edge canting : 0.1234 OK",
      "//m[0] :  have:  0.50  want:  0.59 ± 0.001",
      "//E_total : -1.25e-18 OK",
    ].join("\n");

    const parsed = parseExpectOutputs(stdout);
    assert.equal(parsed.checks.length, 7);
    assert.equal(parsed.checks[0]!.label, "MuMax3 expect(energy_ratio_R)");
    assert.equal(parsed.checks[0]!.passed, true);
    assert.equal(parsed.checks[1]!.label, "MuMax3 expect(m[0])");
    assert.equal(parsed.checks[1]!.passed, true);
    assert.equal(parsed.checks[4]!.label, "MuMax3 expect(edge canting)");
    assert.equal(parsed.checks[4]!.passed, true);

    // Real MuMax3 failure format (`have: ... want: ... ± ...`) MUST set passed=false
    const failCheck = parsed.checks[5]!;
    assert.equal(failCheck.label, "MuMax3 expect(m[0])");
    assert.equal(failCheck.passed, false);
    assert.equal(failCheck.observed, 0.5);
    assert.equal(failCheck.expected, "0.59 ± 0.001");

    // A printed expectation name is user-defined and does not establish a final physical channel.
    assert.equal(parsed.observables.energy_ratio_R, 3.4916e-7);
    assert.equal(parsed.observables.m_0, 0.5);
    assert.equal(parsed.observables.mx_final, undefined);
    assert.equal(parsed.observables.m_1, 0.63278);
    assert.equal(parsed.observables.my_final, undefined);
    assert.equal(parsed.observables.m_2, -0.08152);
    assert.equal(parsed.observables.mz_final, undefined);
    assert.equal(parsed.observables.edge_canting, 0.1234);
    assert.equal(parsed.observables.e_total_final, undefined);
  });

  it("keeps the standalone runner-solver alive through idle polls and exits cleanly on SIGTERM", async () => {
    const workerId = "runner-solver-keepalive-test";
    const token = "keepalive-worker-token";
    const portal = await startPortal(token, workerId);
    try {
      const idlePolls = new Promise<void>((resolve) => {
        let emptyClaims = 0;
        portal.server.prependListener("request", (request, response) => {
          if (request.method === "POST" && request.url === "/api/workers/claim") {
            response.once("finish", () => {
              if (response.statusCode === 204 && ++emptyClaims === 3) resolve();
            });
          }
        });
      });
      const mainJs = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../dist/main.js");
      const child = spawn(process.execPath, [mainJs], {
        env: {
          ...process.env,
          FULLMAGVALID_HUB_URL: portal.baseUrl,
          FULLMAGVALID_WORKER_ID: workerId,
          FULLMAGVALID_WORKER_TOKEN: token,
          FULLMAGVALID_POLL_INTERVAL_MS: "150",
          CUDA_VISIBLE_DEVICES: "",
        },
        stdio: ["ignore", "pipe", "pipe"],
      });

      let stdout = "";
      let stderr = "";
      child.stdout.setEncoding("utf8").on("data", (chunk: string) => { stdout += chunk; });
      child.stderr.setEncoding("utf8").on("data", (chunk: string) => { stderr += chunk; });
      const closed = new Promise<{ code: number | null; signal: NodeJS.Signals | null }>((resolve, reject) => {
        child.once("error", reject);
        child.once("close", (code, signal) => resolve({ code, signal }));
      });
      const timer = new AbortController();
      const timeout = delay(15_000, undefined, { ref: false, signal: timer.signal }).then(() =>
        assert.fail(`Worker did not finish idle polling or shutdown in time. stdout=${stdout} stderr=${stderr}`),
      );
      try {
        await Promise.race([
          idlePolls,
          closed.then(({ code, signal }) => {
            assert.fail(`Worker exited before three idle polls (${code ?? signal}). stdout=${stdout} stderr=${stderr}`);
          }),
          timeout,
        ]);
        assert.match(stdout, /"event":"testlab\.worker\.started"/);
        assert.ok(child.kill("SIGTERM"), "worker should still be running after three idle polls");
        const { code, signal } = await Promise.race([closed, timeout]);
        assert.equal(signal, null);
        assert.equal(code, 0, `Expected clean exit on SIGTERM, got ${code}; stderr=${stderr}`);
        assert.doesNotMatch(stderr, /unsettled top-level await/i);
      } finally {
        timer.abort();
        if (child.exitCode === null && child.signalCode === null) child.kill("SIGKILL");
        await closed.catch(() => undefined);
      }
    } finally {
      await portal.stop();
    }
  });

  it("delegates Fullmag script execution to backend container via provisioner exec_solver and enforces server-owned binding", async () => {
    const provToken = "prov-secret-exec-solver-test";
    const workerToken = "worker-secret-exec-solver-test";
    const workerId = "solver-container-exec-test";
    const dir = mkdtempSync(path.join(os.tmpdir(), "fullmagvalid-exec-e2e-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "db", "testlab.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });
    const server = createPortalServer({
      store,
      provisionerToken: provToken,
      workerCredentials: [
        {
          token: workerToken,
          worker_id: workerId,
          worker_type: "runner-solver",
          allowed_environment_ids: ["env-fullmag-solver-gpu", "env-fullmag-solver"],
        },
      ],
    });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const baseUrl = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    const workerHeaders = { "Content-Type": "application/json" };
    const provHeaders = {
      "Content-Type": "application/json",
      Authorization: `Bearer ${provToken}`,
    };
    try {
      // Bring host provisioner node online
      const hbRes = await fetch(`${baseUrl}/api/provisioner/heartbeat`, {
        method: "POST",
        headers: provHeaders,
        body: JSON.stringify({
          node_id: "eos-test",
          hostname: "eos-test",
          capabilities: ["fullmag-checkout-provision", "gpu"],
          gpu_available: true,
          gpu_devices: [{ uuid: "GPU-aaaa-1111", model: "RTX Test", index: 0, vram_total_mb: 10240 }],
          checkouts: [{ checkout_id: "master", path: "/repo", branch: "master", commit_sha: "02b0677fe8948a34e779397dd723da22021d971f", running: true, healthy: true }],
        }),
      });
      assert.equal(hbRes.status, 200);

      // Register scenario targeting Fullmag solver checkout
      const scenRes = await fetch(`${baseUrl}/api/scenarios`, {
        method: "POST",
        headers: workerHeaders,
        body: JSON.stringify({
          scenario_id: "container-exec-demag-test",
          title: "Container Exec Demag Test",
          goal: "Verify Fullmag script delegates into backendContainer via exec_solver.",
          mode: "solver_headless",
          profile: "fullmag-fem-gpu",
          target_checkout: "master",
          entrypoint_source: "import fullmag as fm\nstudy = fm.study('container_exec')\n",
          steps: [{ step_id: "s1", action: "Run inside backend container" }],
          assertions: [
            { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
            {
              assertion_id: "a2",
              step_id: "s1",
              kind: "numeric.close",
              actual: { artifact: "observables.json", field: "kxx" },
              reference: { field: "kxx" },
              expected_value: -0.3333333333,
              atol: 5e-4,
              rtol: 0,
              unit: "T",
            },
          ],
        }),
      });
      assert.equal(scenRes.status, 201);

      const runRes = await fetch(`${baseUrl}/api/runs`, {
        method: "POST",
        headers: workerHeaders,
        body: JSON.stringify({
          scenario_id: "container-exec-demag-test",
          environment_id: "env-fullmag-solver-gpu",
          requested_node_id: "eos-test",
          requested_solver_spec: {
            engine: "fullmag",
            discretization: "fem",
            device: "gpu",
            precision: "double",
            fem_demag: "poisson_robin",
          },
        }),
      });
      assert.equal(runRes.status, 202);
      const enq = (await runRes.json()) as { lab_run_id: string; attempt_id: string };

      // Background fake provisioner handling provision -> exec_solver -> cleanup
      const seenModes: string[] = [];
      let seenExecPayload: {
        script_rel_path: string;
        files: Array<{ path: string; content_base64: string }>;
        env: Record<string, string>;
      } | null = null;
      let seenContainerForExec: string | null = null;
      let stopProv = false;
      const provLoop = (async () => {
        while (!stopProv) {
          const claimRes = await fetch(`${baseUrl}/api/provisioner/claim`, {
            method: "POST",
            headers: provHeaders,
            body: JSON.stringify({ node_id: "eos-test" }),
          });
          if (claimRes.status === 200) {
            const { job } = (await claimRes.json()) as { job: Record<string, unknown> };
            const mode = String(job.mode);
            seenModes.push(mode);
            if (mode === "reuse_or_build" || mode === "rebuild") {
              await fetch(`${baseUrl}/api/provisioner/jobs/${job.job_id}/complete`, {
                method: "POST",
                headers: provHeaders,
                body: JSON.stringify({
                  status: "ready",
                  result: {
                    checkout_id: "master",
                    branch: "master",
                    commit_sha: "02b0677fe8948a34e779397dd723da22021d971f",
                    compose_project: "fullmag-master",
                    target_url: "http://127.0.0.1:18081",
                    backend_api_url: "http://127.0.0.1:18081",
                    reused_running_group: true,
                    backend_container: "fullmag-master-backend-1",
                    ephemeral_dir: `/tmp/testlab-ephemeral-${job.attempt_id}`,
                    attached_network: "fullmag-master_default",
                    attached_container: "runner-solver-1",
                  },
                }),
              });
            } else if (mode === "exec_solver") {
              seenContainerForExec = String(job.backend_container);
              seenExecPayload = job.exec_payload as typeof seenExecPayload;
              const obs = JSON.stringify({ kxx: -0.3333333333, e_demag_final: 1.06e-21 });
              const execManifest = JSON.stringify({
                run_id: "native_run_fem_gpu_001",
                resolved_lane: "fem_gpu",
                resolved_backend: "fem",
                resolved_device: "gpu",
                confirmed_gpu_uuid: "GPU-aaaa-1111",
                confirmed_gpu_model: "RTX Test",
                fidelity_status: "verified",
                build_identity: {
                  git_commit: "02b0677fe8948a34e779397dd723da22021d971f",
                  source_snapshot_sha256: "a".repeat(64),
                  worktree_state: "clean",
                  built_at_utc: "2026-12-11T23:00:00Z",
                },
                resolved_solver_spec: {
                  engine: "fullmag",
                  discretization: "fem",
                  device: "gpu",
                  precision: "double",
                  fem_demag: "poisson_robin",
                  gpu_uuid: "GPU-aaaa-1111",
                  gpu_model: "RTX Test",
                },
              });
              await fetch(`${baseUrl}/api/provisioner/jobs/${job.job_id}/complete`, {
                method: "POST",
                headers: provHeaders,
                body: JSON.stringify({
                  status: "ready",
                  result: {
                    exit_code: 0,
                    duration_ms: 420,
                    stdout: "FEM GPU container execution succeeded\n",
                    stderr: "",
                    rusage: { cpu_time_s: 0.35, ram_peak_bytes: 32_000_000 },
                    output_files: [
                      { path: "observables.json", content_base64: Buffer.from(obs).toString("base64") },
                      { path: "fullmag_execution.json", content_base64: Buffer.from(execManifest).toString("base64") },
                      { path: "../escape.txt", content_base64: Buffer.from("blocked").toString("base64") },
                    ],
                  },
                }),
              });
            } else if (mode === "cleanup") {
              await fetch(`${baseUrl}/api/provisioner/jobs/${job.job_id}/complete`, {
                method: "POST",
                headers: provHeaders,
                body: JSON.stringify({ status: "ready", result: { cleaned: true, detached_network: true } }),
              });
            }
          }
          await delay(30);
        }
      })();

      try {
        const worker = createSolverRunnerLoop({
          baseUrl,
          workerId,
          workerToken,
          nodeId: "eos-test",
          environmentIds: ["env-fullmag-solver-gpu", "env-fullmag-solver"],
          gpuDevices: [{ uuid: "GPU-aaaa-1111", model: "RTX Test", index: 0, vram_total_mb: 10240 }],
          pollIntervalMs: 50,
          adapter: new ProcessSolverTargetAdapter({
            samplePeriodMs: 40,
            gpuProbe: async () => ({
              samples: [
                {
                  deviceId: "GPU-aaaa-1111",
                  model: "RTX Test",
                  driverVersion: "560.94",
                  gpuUtilPct: 45,
                  vramUsedBytes: 512 * 1024 * 1024,
                  exclusive: true,
                },
              ],
            }),
          }),
        });
        const processed = await worker.runOnce();
        assert.equal(processed, true);
      } finally {
        stopProv = true;
        await provLoop;
      }

      assert.deepEqual(seenModes, ["reuse_or_build", "exec_solver", "cleanup"]);
      assert.equal(seenContainerForExec, "fullmag-master-backend-1");
      assert.ok(seenExecPayload, "expected exec_payload delivered to provisioner");
      assert.equal(seenExecPayload!.script_rel_path, "scenario.py");
      const stagedPaths = seenExecPayload!.files.map((f) => f.path);
      assert.ok(stagedPaths.includes("_testlab_supervisor.py"));
      assert.ok(stagedPaths.includes("harness/fullmagvalid_harness.py"));
      assert.ok(stagedPaths.includes("package/scenario.py"));
      assert.equal(seenExecPayload!.env.CUDA_VISIBLE_DEVICES, "GPU-aaaa-1111");

      const finalRunRes = await fetch(`${baseUrl}/api/runs/${enq.lab_run_id}`);
      const finalRun = (await finalRunRes.json()) as {
        run: { verdict: string; status: string; attempts: Array<{ resolved_lane: string | null; artifacts: Array<{ relative_path: string }> }> };
      };
      assert.equal(finalRun.run.status, "completed");
      assert.equal(finalRun.run.verdict, "passed");
      const att = finalRun.run.attempts[0]!;
      assert.equal(att.resolved_lane, "fem_gpu");
      assert.ok(!att.artifacts.some((a) => a.relative_path.includes("escape.txt")));
    } finally {
      await new Promise<void>((resolve, reject) =>
        server.close((err) => (err ? reject(err) : resolve())),
      );
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
