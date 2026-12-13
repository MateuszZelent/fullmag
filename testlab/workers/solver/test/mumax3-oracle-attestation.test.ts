import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import {
  FMV_MUMAX3_EPILOGUE_VERSION,
  Mumax3OracleAdapter,
  normalizeCudaComputeCapability,
} from "../dist/index.js";

test("Mumax3OracleAdapter captures full mumax3 -v + Docker RepoDigests[0], detects sm_XX compute capability, and emits FMV_MUMAX3_EPILOGUE_VERSION", async () => {
  assert.equal(FMV_MUMAX3_EPILOGUE_VERSION, "fmv-epilogue-v2");
  assert.equal(normalizeCudaComputeCapability("8.6"), "sm_86");
  assert.equal(normalizeCudaComputeCapability("8.9\n"), "sm_89");
  assert.equal(normalizeCudaComputeCapability("9.0a"), "sm_90a");
  assert.equal(normalizeCudaComputeCapability("sm_80"), "sm_80");
  assert.equal(normalizeCudaComputeCapability("//GPU info: NVIDIA RTX"), null);

  const calls: Array<{ bin: string; args: readonly string[] }> = [];
  const adapter = new Mumax3OracleAdapter({
    dockerImage: "ghcr.io/fullmag/mumax3:3.10-cuda12.4",
    dockerBin: "docker",
    nvidiaSmiBin: "nvidia-smi",
    commandRunner: async (bin: string, args: readonly string[]) => {
      calls.push({ bin, args });
      if (bin === "docker" && args[0] === "image" && args[1] === "inspect") {
        return {
          stdout: "ghcr.io/fullmag/mumax3@sha256:aaa111bbb222ccc333ddd444eee555fff666777888999000aaabbbcccdddeee1\n",
          stderr: "",
        };
      }
      if (bin === "docker" && args[0] === "run" && args.includes("-v")) {
        return {
          stdout:
            "mumax 3.10 [linux_amd64 go1.22.2 cuda12.4]\n(c) Arne Vansteenkiste, Dynamat Lab, Gent University, Belgium\nThis is free software without any warranty. See license.txt\n",
          stderr: "",
        };
      }
      if (bin === "nvidia-smi" && args.some((a) => a.startsWith("--query-gpu=compute_cap"))) {
        return { stdout: "8.6\n", stderr: "" };
      }
      return { stdout: "", stderr: "" };
    },
  });

  const version = await adapter.detectVersion();
  assert.ok(
    version.includes("mumax 3.10 [linux_amd64 go1.22.2 cuda12.4]"),
    `Expected full mumax3 -v banner in detectVersion(), got '${version}'`,
  );
  assert.ok(
    !version.toLowerCase().includes("free software"),
    `Expected license boilerplate to be stripped from detectVersion(), got '${version}'`,
  );
  assert.ok(
    version.includes("@sha256:aaa111bbb222ccc333ddd444eee555fff666777888999000aaabbbcccdddeee1"),
    `Expected Docker RepoDigests[0] digest in detectVersion(), got '${version}'`,
  );

  const gpuArch = await adapter.detectGpuArch("GPU-11112222-3333-4444-5555-666677778888");
  assert.equal(gpuArch, "sm_86");
});

test("Mumax3OracleAdapter.executeAttempt propagates detected oracle_version, gpu_arch=sm_XX, and epilogue_version into resolvedSolverSpec and oracle_execution.json", async () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-oracle-ver-e2e-"));
  try {
    const pkgDir = path.join(dir, "pkg");
    const workDir = path.join(dir, "work");
    const outDir = path.join(dir, "out");
    mkdirSync(pkgDir, { recursive: true });
    mkdirSync(workDir, { recursive: true });
    mkdirSync(outDir, { recursive: true });
    writeFileSync(
      path.join(pkgDir, "reference.mx3"),
      "SetGridsize(4, 4, 1)\nSetCellsize(4e-9, 4e-9, 4e-9)\nRelax()\n",
      "utf8",
    );

    const fakeMumax = path.join(dir, "fake-mumax3.sh");
    writeFileSync(
      fakeMumax,
      [
        "#!/usr/bin/env bash",
        "set -euo pipefail",
        'if [ "${1:-}" = "-v" ]; then echo "mumax 3.10-cuda12.4-native"; exit 0; fi',
        'OUT_DIR=""',
        'while [ "$#" -gt 0 ]; do',
        '  if [ "$1" = "-o" ]; then OUT_DIR="$2"; shift 2; else shift; fi',
        "done",
        'mkdir -p "$OUT_DIR"',
        'printf "# t (s)\\tmx ()\\tmy ()\\tmz ()\\n1e-9\\t0.5\\t0\\t0.5\\n" > "$OUT_DIR/table.txt"',
        'echo "//Using CUDA 0: NVIDIA RTX 4090 (24564MB)"',
      ].join("\n") + "\n",
      { mode: 0o755 },
    );

    const fakeNvidiaSmi = path.join(dir, "fake-nvidia-smi.sh");
    writeFileSync(
      fakeNvidiaSmi,
      [
        "#!/usr/bin/env bash",
        "set -euo pipefail",
        'case "${1:-}" in',
        '  --query-gpu=compute_cap*) echo "8.9"; exit 0 ;;',
        "  *) exit 1 ;;",
        "esac",
      ].join("\n") + "\n",
      { mode: 0o755 },
    );

    const adapter = new Mumax3OracleAdapter({
      dockerImage: null,
      mumax3Bin: fakeMumax,
      nvidiaSmiBin: fakeNvidiaSmi,
      samplePeriodMs: 50,
    });

    const outcome = await adapter.executeAttempt({
      assignment: {
        attempt_id: "att_ver_1",
        lab_run_id: "run_ver_1",
        scenario_id: "ver-check",
        version_id: "v1",
        mode: "solver_headless",
        requested_profile: "mumax3-cuda-fp32",
        timeout_s: 30,
        requested_solver_spec: {
          engine: "mumax3",
          discretization: "fdm",
          device: "gpu",
          precision: "single",
          script_path: "reference.mx3",
        },
      } as never,
      packageDir: pkgDir,
      workDir,
      outputDir: outDir,
      signal: new AbortController().signal,
      isCancelled: () => false,
      isTimedOut: () => false,
      appendLog: () => {},
      flushLogs: async () => {},
      updateStage: async () => {},
      setTargetExecutionId: async () => {},
      uploadArtifact: async () => ({} as never),
      uploadFile: async () => ({} as never),
    } as never);

    assert.equal(outcome.status, "completed");
    assert.equal(outcome.resolvedSolverSpec?.oracle_version, "mumax 3.10-cuda12.4-native");
    assert.equal(outcome.resolvedSolverSpec?.gpu_arch, "sm_89");
    assert.equal(outcome.resolvedSolverSpec?.epilogue_version, "fmv-epilogue-v2");

    const execReceipt = JSON.parse(readFileSync(path.join(outDir, "oracle_execution.json"), "utf8"));
    assert.equal(execReceipt.gpu_arch, "sm_89");
    assert.equal(execReceipt.epilogue_version, "fmv-epilogue-v2");
    assert.equal(execReceipt.oracle_capture_version, "ovf_epilogue_v2");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
