import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";

import { createPortalServer } from "@testlab/api";
import { TestLabStore } from "@testlab/orchestration";
import type { CertifiedAttemptResult, LabRunRecord, TelemetrySampleRow } from "@testlab/contracts";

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
        mumax3: { mumax3Bin: fakeMumaxBin, dockerImage: null },
      });
      const loop = createSolverRunnerLoop({
        baseUrl: portal.baseUrl,
        workerId: "runner-solver-v3",
        workerToken: "secret-v3-worker-token",
        capabilities: ["python3", "cpu", "gpu", "mumax3", "nvidia-telemetry"],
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
      assert.match(mxRun.resolved_solver_spec?.oracle_version ?? "", /mumax3/);
      const mxObsRes = await fetch(
        `${portal.baseUrl}/api/attempts/${mxRun.attempts[0]!.attempt_id}/artifacts/observables.json`,
      );
      assert.equal(mxObsRes.status, 200);
      const mxObs = (await mxObsRes.json()) as Record<string, number>;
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
    def __init__(self, steps, precision="double", device="cpu"):
        self.status = "completed"
        self.steps = steps
        self.precision = precision
        self.device = device
        self.mode = "strict"

class _Sim:
    def __init__(self, prob):
        self.prob = prob
    def run(self, until=None, output_dir=None):
        alpha = self.prob.magnets[0].material.alpha
        if alpha > 0.5:
            return _Res([_Step(0.0, -1.0, 0.99, 0.0, 0.1), _Step(until or 1e-9, -2.0, 0.0, 0.0, 1.0)])
        return _Res([_Step(0.0, -1.0, 0.99, 0.0, 0.1), _Step(until or 1e-9, -1.0 - 1e-8, 0.99, 0.0, 0.1)])

class _Study:
    def __init__(self):
        self._alpha = 1.0
        self.stages = self
    def engine(self, e): return self
    def device(self, d, precision="double"): return self
    def mode(self, m): return self
    def add_run(self, until, stage_id=None):
        mat = types.SimpleNamespace(alpha=self._alpha)
        mag = types.SimpleNamespace(material=mat, m0=types.SimpleNamespace(value=(0.99, 0.0, 0.1)))
        prob = types.SimpleNamespace(magnets=[mag], runtime=types.SimpleNamespace(backend="fdm", device="cpu"))
        captured.append(types.SimpleNamespace(stage_id=stage_id, problem=prob, default_until_seconds=until, action=None))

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
    os.environ["FULLMAGVALID_SOLVER_SPEC_JSON"] = json.dumps({
        "engine": "fullmag", "discretization": "fdm", "device": "cpu", "precision": "double"
    })
    run_script_under_supervisor(script_file, out_dir)
    obs = json.loads((out_dir / "observables.json").read_text(encoding="utf-8"))
    ser = json.loads((out_dir / "series.json").read_text(encoding="utf-8"))
    exe = json.loads((out_dir / "fullmag_execution.json").read_text(encoding="utf-8"))
    assert obs["stages_executed"] == 2, obs
    assert abs(obs["energy_ratio_R"] - 1e-8) < 1e-12, obs
    assert len(ser["x"]) >= 3 and "e_total" in ser["channels"], ser
    assert exe["provenance_verified"] is True, exe
    assert exe["resolved_lane"] == "fdm_cpu", exe
    assert exe["fidelity_status"] == "verified", exe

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
        mumax3: { mumax3Bin: failingMumaxBin, dockerImage: null },
      });
      const hardenedLoop = createSolverRunnerLoop({
        baseUrl: portal.baseUrl,
        workerId: "runner-solver-hardened",
        workerToken: "secret-hardening-token",
        capabilities: ["python3", "cpu", "gpu", "mumax3", "nvidia-telemetry"],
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
});
