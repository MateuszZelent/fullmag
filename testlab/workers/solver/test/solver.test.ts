import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { createPortalServer } from "@testlab/api";
import { TestLabStore } from "@testlab/orchestration";
import type { CertifiedAttemptResult, TelemetrySampleRow } from "@testlab/contracts";

import { createSolverRunnerLoop, ProcessSolverTargetAdapter } from "../dist/index.js";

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
        allowed_environment_ids: ["env-solver-cpu", "env-solver-gpu"],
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

      // Verify Case 5: Multi-GPU telemetry records every GPU device in telemetry.jsonl and summary.gpu_devices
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
              driverVersion: "560.35.03",
              gpuUtilPct: 60,
              vramUsedBytes: 1024 * 1024 * 1024,
              exclusive: true,
            },
            {
              deviceId: "GPU-BBB",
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
        adapter: multiGpuAdapter,
      });
      assert.equal(await multiLoop.runOnce(), true);
      const multiRes = await fetch(
        `${portal.baseUrl}/api/attempts/${runMultiGpu.attempt_id}/result`,
      );
      const { result: multiResult } = (await multiRes.json()) as { result: CertifiedAttemptResult };
      assert.equal(multiResult.verdict, "passed");
      assert.equal(multiResult.telemetry_complete, true);
      assert.equal(multiResult.telemetry_summary?.gpu_devices?.length, 2);
      assert.equal(multiResult.telemetry_summary?.gpu_device_id, "GPU-AAA,GPU-BBB");
      assert.equal(multiResult.telemetry_summary?.vram_peak_bytes, 3072 * 1024 * 1024);
    } finally {
      await portal.stop();
    }
  });
});
