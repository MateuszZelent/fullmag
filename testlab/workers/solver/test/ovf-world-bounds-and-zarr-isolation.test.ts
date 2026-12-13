import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { zstdDecompressSync } from "node:zlib";

import type {
  FemGpuExecutionReceiptV1,
  StageProvenanceRecord,
  WorkerCompleteAttemptRequest,
} from "@testlab/contracts";
import {
  createSolverRunnerLoop,
  filterUploadableOutputFiles,
  Mumax3OracleAdapter,
  parseOvf2Buffer,
  ProcessSolverTargetAdapter,
} from "../dist/index.js";

function makeSyntheticOvf2Binary4(params: {
  xnodes: number;
  ynodes: number;
  znodes: number;
  xstepsize: number;
  ystepsize: number;
  zstepsize: number;
  xmin?: number;
  ymin?: number;
  zmin?: number;
  xmax?: number;
  ymax?: number;
  zmax?: number;
  xbase?: number;
  ybase?: number;
  zbase?: number;
  meshunit?: string;
  extraHeaderLines?: readonly string[];
}): Buffer {
  const totalCells = params.xnodes * params.ynodes * params.znodes;
  const headerLines = [
    "# OOMMF OVF 2.0",
    "# Segment count: 1",
    "# Begin: Segment",
    "# Begin: Header",
    "# Title: m",
    "# meshtype: rectangular",
    `# meshunit: ${params.meshunit ?? "m"}`,
    ...(params.xmin !== undefined ? [`# xmin: ${params.xmin}`] : []),
    ...(params.ymin !== undefined ? [`# ymin: ${params.ymin}`] : []),
    ...(params.zmin !== undefined ? [`# zmin: ${params.zmin}`] : []),
    ...(params.xmax !== undefined ? [`# xmax: ${params.xmax}`] : []),
    ...(params.ymax !== undefined ? [`# ymax: ${params.ymax}`] : []),
    ...(params.zmax !== undefined ? [`# zmax: ${params.zmax}`] : []),
    ...(params.xbase !== undefined ? [`# xbase: ${params.xbase}`] : []),
    ...(params.ybase !== undefined ? [`# ybase: ${params.ybase}`] : []),
    ...(params.zbase !== undefined ? [`# zbase: ${params.zbase}`] : []),
    "# valuedim: 3",
    "# valuelabels: m_x m_y m_z",
    "# valueunits: 1 1 1",
    `# xnodes: ${params.xnodes}`,
    `# ynodes: ${params.ynodes}`,
    `# znodes: ${params.znodes}`,
    `# xstepsize: ${params.xstepsize}`,
    `# ystepsize: ${params.ystepsize}`,
    `# zstepsize: ${params.zstepsize}`,
    ...(params.extraHeaderLines ?? []),
    "# End: Header",
    "# Begin: Data Binary 4",
    "",
  ];
  const headerBuf = Buffer.from(headerLines.join("\n"), "utf8");
  const payload = Buffer.alloc(4 * (1 + totalCells * 3));
  payload.writeFloatLE(1234567.0, 0);
  let offset = 4;
  for (let i = 0; i < totalCells; i += 1) {
    payload.writeFloatLE(1.0, offset);
    payload.writeFloatLE(0.0, offset + 4);
    payload.writeFloatLE(0.0, offset + 8);
    offset += 12;
  }
  const trailer = Buffer.from("\n# End: Data Binary 4\n# End: Segment\n", "utf8");
  return Buffer.concat([headerBuf, payload, trailer]);
}

test("parses world bounds xmin..zmax and base coordinates from OVF 2.0 header", () => {
  const buf = makeSyntheticOvf2Binary4({
    xnodes: 4,
    ynodes: 2,
    znodes: 1,
    xmin: -20e-9,
    ymin: -10e-9,
    zmin: -2.5e-9,
    xmax: 20e-9,
    ymax: 10e-9,
    zmax: 2.5e-9,
    xbase: -15e-9,
    ybase: -5e-9,
    zbase: 0.0,
    xstepsize: 10e-9,
    ystepsize: 10e-9,
    zstepsize: 5e-9,
  });
  const parsed = parseOvf2Buffer(buf);
  assert.equal(parsed.xmin, -20e-9);
  assert.equal(parsed.ymin, -10e-9);
  assert.equal(parsed.zmin, -2.5e-9);
  assert.equal(parsed.xmax, 20e-9);
  assert.equal(parsed.ymax, 10e-9);
  assert.equal(parsed.zmax, 2.5e-9);
  assert.equal(parsed.xbase, -15e-9);
  assert.equal(parsed.ybase, -5e-9);
  assert.equal(parsed.zbase, 0.0);

  // Derives xbase = xmin + 0.5 * xstepsize and missing xmax / xmin when omitted, including meshunit scaling
  const derivedFromMin = parseOvf2Buffer(
    makeSyntheticOvf2Binary4({
      xnodes: 4,
      ynodes: 2,
      znodes: 1,
      xmin: -20,
      ymax: 10,
      zmin: -2.5,
      xstepsize: 10,
      ystepsize: 10,
      zstepsize: 5,
      meshunit: "nm",
    }),
  );
  assert.ok(Math.abs(derivedFromMin.xmin - -20e-9) < 1e-22);
  assert.ok(Math.abs(derivedFromMin.xmax - 20e-9) < 1e-22);
  assert.ok(Math.abs(derivedFromMin.xbase - -15e-9) < 1e-22);
  assert.ok(Math.abs(derivedFromMin.ymin - -10e-9) < 1e-22);
  assert.ok(Math.abs(derivedFromMin.ymax - 10e-9) < 1e-22);
  assert.ok(Math.abs(derivedFromMin.ybase - -5e-9) < 1e-22);
  assert.ok(Math.abs(derivedFromMin.zbase - 0.0) < 1e-22);

  // Rejects non-finite or geometrically inconsistent world bounds fail-closed
  assert.throws(
    () =>
      parseOvf2Buffer(
        makeSyntheticOvf2Binary4({
          xnodes: 4,
          ynodes: 2,
          znodes: 1,
          xstepsize: 10e-9,
          ystepsize: 10e-9,
          zstepsize: 5e-9,
          extraHeaderLines: ["# xmin: NaN"],
        }),
      ),
    /xmin/i,
  );
  assert.throws(
    () =>
      parseOvf2Buffer(
        makeSyntheticOvf2Binary4({
          xnodes: 4,
          ynodes: 2,
          znodes: 1,
          xmin: 20e-9,
          xmax: -20e-9,
          xstepsize: 10e-9,
          ystepsize: 10e-9,
          zstepsize: 5e-9,
        }),
      ),
    /world bounds|xmin|xmax/i,
  );
});

test("excludes raw .zarr chunk directories from Base64 artifact upload walk", () => {
  const files = [
    "observables.json",
    "series.json",
    "field3d_comparison.json",
    "field3d_slice_xy.png",
    "results.zarr/.zgroup",
    "results.zarr/stages/stage_0000/fields/m/0.0.0",
  ];
  assert.deepEqual(filterUploadableOutputFiles(files), [
    "observables.json",
    "series.json",
    "field3d_comparison.json",
    "field3d_slice_xy.png",
  ]);
  assert.deepEqual(
    filterUploadableOutputFiles([
      "stage_0001/artifacts/fields/m.zarr/0.0.0",
      "final_field.zarr.tar.zst",
      "fullmag_execution.json",
    ]),
    ["final_field.zarr.tar.zst", "fullmag_execution.json"],
  );
});

test("Mumax3OracleAdapter caches final_m.ovf in oracle-ovf-cache/<script_sha256>/final_m.ovf and streams > 16 MiB OVF without Base64 cap rejection", async () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-ovf-stream-cache-"));
  try {
    const pkgDir = path.join(dir, "pkg");
    const workDir = path.join(dir, "work");
    const outDir = path.join(dir, "out");
    const cacheDir = path.join(dir, "oracle-ovf-cache");
    mkdirSync(pkgDir, { recursive: true });
    mkdirSync(workDir, { recursive: true });
    mkdirSync(outDir, { recursive: true });

    // 1_500_000 cells * 12 bytes/cell = 18_000_000 bytes (~17.17 MiB > old 16 MiB cap and > 4 MiB threshold)
    const mx3Raw = "SetGridsize(1500, 1000, 1)\nSetCellsize(2e-9, 2e-9, 2e-9)\nRelax()\n";
    const scriptSha256 = createHash("sha256").update(Buffer.from(mx3Raw, "utf8")).digest("hex");
    writeFileSync(path.join(pkgDir, "reference.mx3"), mx3Raw, "utf8");

    const largeOvfSource = path.join(dir, "synthetic_large.ovf");
    writeFileSync(
      largeOvfSource,
      makeSyntheticOvf2Binary4({
        xnodes: 1500,
        ynodes: 1000,
        znodes: 1,
        xmin: 0,
        ymin: 0,
        zmin: 0,
        xmax: 3000e-9,
        ymax: 2000e-9,
        zmax: 2e-9,
        xstepsize: 2e-9,
        ystepsize: 2e-9,
        zstepsize: 2e-9,
      }),
    );
    const expectedSha256 = createHash("sha256").update(readFileSync(largeOvfSource)).digest("hex");

    const fakeMumax = path.join(dir, "fake-mumax3-large.sh");
    writeFileSync(
      fakeMumax,
      [
        "#!/usr/bin/env bash",
        "set -euo pipefail",
        'if [ "${1:-}" = "-v" ]; then echo "mumax 3.10-mock"; exit 0; fi',
        'OUT_DIR=""',
        'MX3_FILE=""',
        'while [ "$#" -gt 0 ]; do',
        '  if [ "$1" = "-o" ]; then OUT_DIR="$2"; shift 2; else MX3_FILE="$1"; shift; fi',
        "done",
        'mkdir -p "$OUT_DIR"',
        'STEM=$(sed -n \'s/^SaveAs(m, "\\(.*\\)")$/\\1/p\' "$MX3_FILE" | tail -n 1)',
        `cp "${largeOvfSource}" "$OUT_DIR/\${STEM}.ovf"`,
        'printf "# t (s)\\tmx ()\\tmy ()\\tmz ()\\n1e-9\\t1\\t0\\t0\\n" > "$OUT_DIR/table.txt"',
        'echo "//Using CUDA 0: NVIDIA RTX 4090 (mock)"',
      ].join("\n") + "\n",
      "utf8",
    );
    chmodSync(fakeMumax, 0o755);

    const streamedUploads = new Map<string, { size: number; sha256: string }>();
    const base64Uploads = new Set<string>();
    const adapter = new Mumax3OracleAdapter({
      dockerImage: null,
      mumax3Bin: fakeMumax,
      oracleOvfCacheDir: cacheDir,
      samplePeriodMs: 50,
    });

    const outcome = await adapter.executeAttempt({
      assignment: {
        attempt_id: "att_large_ovf_1",
        lab_run_id: "run_large_ovf_1",
        scenario_id: "large-ovf-test",
        version_id: "v1",
        mode: "solver_headless",
        requested_profile: "mumax3-cuda-fp32",
        timeout_s: 60,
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
      uploadArtifact: async (relPath) => {
        base64Uploads.add(relPath);
        return {} as never;
      },
      uploadFile: async (relPath, filePath) => {
        const buf = readFileSync(filePath);
        streamedUploads.set(relPath, {
          size: buf.length,
          sha256: createHash("sha256").update(buf).digest("hex"),
        });
        return {} as never;
      },
    } as never);

    assert.equal(outcome.status, "completed");
    assert.ok(!base64Uploads.has("final_m.ovf"), "final_m.ovf must never use Base64 uploadArtifact");
    assert.ok(streamedUploads.has("final_m.ovf"), "Expected >16 MiB final_m.ovf to be uploaded via uploadFile stream");
    assert.ok(streamedUploads.get("final_m.ovf")!.size > 16 * 1024 * 1024);
    assert.equal(streamedUploads.get("final_m.ovf")!.sha256, expectedSha256);

    const ovfSummary = JSON.parse(readFileSync(path.join(outDir, "ovf_summary.json"), "utf8")) as {
      file: string;
      ovf_uploaded: boolean;
      ovf_upload_skipped_reason: string | null;
    };
    assert.equal(ovfSummary.file, "final_m.ovf");
    assert.equal(ovfSummary.ovf_uploaded, true);
    assert.equal(ovfSummary.ovf_upload_skipped_reason, null);

    const cachedOvfPath = path.join(cacheDir, scriptSha256, "final_m.ovf");
    assert.equal(existsSync(cachedOvfPath), true, `Expected cached OVF at ${cachedOvfPath}`);
    const cachedSha = createHash("sha256").update(readFileSync(cachedOvfPath)).digest("hex");
    assert.equal(cachedSha, expectedSha256);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("ProcessSolverTargetAdapter isolates TESTLAB_SCRATCH_DIR, archives final_field.zarr.tar.zst only per retain_raw_field_archive, and forwards stages_provenance & fem_gpu_receipt to completeAttempt", async () => {
  const streamedByAttempt = new Map<string, Map<string, Buffer>>();
  const base64ByAttempt = new Map<string, Set<string>>();
  const completions = new Map<string, WorkerCompleteAttemptRequest>();

  const makeFemReceipt = (): FemGpuExecutionReceiptV1 => ({
    schema_version: "FemGpuExecutionReceipt.v1",
    execution_class: "device_resident",
    accounting_valid: true,
    hot_loop_compute_h2d_bytes: 0,
    hot_loop_compute_d2h_bytes: 0,
    hot_loop_artifact_d2h_bytes: 0,
    fallback_count: 0,
    executed_host_operator_mask: 0,
    resolved_host_operator_mask: 0,
    poisson_solver_backend: "device_amgx_or_cg",
    minimizer_algorithm: null,
  });

  const stageProv: StageProvenanceRecord = {
    stage_index: 1,
    stage_id: "stage_1",
    study_kind: "TimeEvolution",
    discretization: "fem",
    device: "gpu",
    precision: "double",
    execution_mode: "strict",
    fem_demag: "poisson_robin",
    integrator: "rk4",
    relaxation: null,
    fallback_occurred: false,
    gpu_uuid: "GPU-11112222-3333-4444-5555-666677778888",
    fem_gpu_receipt: makeFemReceipt(),
  };

  const scriptPy = [
    "import json, os, sys",
    "from pathlib import Path",
    "out_dir = Path(os.environ['TESTLAB_OUTPUT_DIR']).resolve()",
    "scratch_dir = Path(os.environ['TESTLAB_SCRATCH_DIR']).resolve()",
    "assert scratch_dir.name == 'scratch_stages'",
    "assert not scratch_dir.is_relative_to(out_dir)",
    "m_zarr = scratch_dir / 'stage_0001' / 'artifacts' / 'fields' / 'm.zarr'",
    "m_zarr.mkdir(parents=True, exist_ok=True)",
    "(m_zarr / '.zarray').write_text(json.dumps({'zarr_format': 2, 'shape': [1, 3, 4]}))",
    "(m_zarr / '0.0.0').write_bytes(b'\\x00' * 96)",
    "# Also drop a stray .zarr chunk inside out_dir to verify filterUploadableOutputFiles blocks it",
    "stray = out_dir / 'results.zarr' / 'stages' / 'stage_0000' / 'fields' / 'm'",
    "stray.mkdir(parents=True, exist_ok=True)",
    "(stray / '0.0.0').write_bytes(b'stray-chunk')",
    "(out_dir / 'observables.json').write_text(json.dumps({'mx_final': 1.0}))",
    "exec_doc = json.loads(os.environ['TEST_EXEC_DOC_JSON'])",
    "(out_dir / 'fullmag_execution.json').write_text(json.dumps(exec_doc))",
    "if os.environ.get('TEST_FORCE_EXIT_1') == '1':",
    "    sys.exit(1)",
  ].join("\n");

  const execDocJson = JSON.stringify({
    run_id: "run-fem-gpu-42",
    target_execution_id: "run-fem-gpu-42",
    resolved_lane: "fem_gpu",
    resolved_solver_spec: {
      engine: "fullmag",
      discretization: "fem",
      device: "gpu",
      precision: "double",
    },
    fidelity_status: "verified",
    fidelity_checks: [],
    stages_provenance: [stageProv],
    fem_gpu_receipt: makeFemReceipt(),
  });

  type QueuedCase = {
    attemptId: string;
    retainPolicy?: "never" | "on_failure" | "always";
    failExit?: boolean;
  };
  const queue: QueuedCase[] = [
    { attemptId: "att_never", retainPolicy: undefined, failExit: false },
    { attemptId: "att_on_fail_ok", retainPolicy: "on_failure", failExit: false },
    { attemptId: "att_on_fail_err", retainPolicy: "on_failure", failExit: true },
    { attemptId: "att_always", retainPolicy: "always", failExit: false },
  ];

  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url ?? "/", "http://127.0.0.1");
    const chunks: Buffer[] = [];
    for await (const chunk of req) {
      chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk));
    }
    const rawBody = Buffer.concat(chunks);

    if (req.method === "POST" && url.pathname === "/api/workers/register") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ worker: { worker_id: "w1" } }));
      return;
    }
    if (req.method === "POST" && url.pathname === "/api/workers/claim") {
      const next = queue.shift();
      if (!next) {
        res.writeHead(204);
        res.end();
        return;
      }
      const pkgSha = next.failExit ? "b".repeat(64) : "a".repeat(64);
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          assignment: {
            attempt_id: next.attemptId,
            lab_run_id: `run_${next.attemptId}`,
            scenario_id: "sc-zarr-isolation",
            version_id: "v1",
            mode: "solver_headless",
            ui_scope: null,
            environment: {
              environment_id: "env-local",
              label: "Local",
              worker_type: "runner-solver",
              capabilities: ["python3", "cpu"],
            },
            requested_profile: "fullmag-fem-gpu",
            requested_solver_spec: {
              engine: "fullmag",
              discretization: "fem",
              device: "gpu",
              precision: "double",
              ...(next.failExit ? { sweep_param_name: "fail_mode", sweep_param_value: "1" } : {}),
            },
            timeout_s: 30,
            manifest: {
              schema_version: "scenario/v1",
              scenario_id: "sc-zarr-isolation",
              title: "Zarr Isolation",
              goal: "Test scratch isolation",
              mode: "solver_headless",
              steps: [{ step_id: "s1", action: "Run" }],
              assertions: [
                {
                  assertion_id: "f3d",
                  kind: "field3d.close",
                  quantity: "m",
                  baseline_source: "oracle_mumax3",
                  invariance: "none",
                  ...(next.retainPolicy ? { retain_raw_field_archive: next.retainPolicy } : {}),
                },
              ],
            },
            manifest_yaml: "",
            package_sha256: pkgSha,
            layout: "flat",
            required_resources: ["cpu"],
            lease_token: "lease_tok",
            lease_generation: 1,
            lease_expires_at: new Date(Date.now() + 120_000).toISOString(),
          },
        }),
      );
      return;
    }
    if (req.method === "GET" && url.pathname.startsWith("/api/workers/packages/")) {
      const isFailPkg = url.pathname.endsWith("b".repeat(64));
      const injected = [
        `import os`,
        `os.environ['TEST_EXEC_DOC_JSON'] = ${JSON.stringify(execDocJson)}`,
        ...(isFailPkg ? [`os.environ['TEST_FORCE_EXIT_1'] = '1'`] : []),
        scriptPy,
      ].join("\n");
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          package: {
            package_sha256: isFailPkg ? "b".repeat(64) : "a".repeat(64),
            files: { "scenario.py": injected },
          },
        }),
      );
      return;
    }
    const streamMatch = url.pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/artifacts-stream$/);
    if (req.method === "PUT" && streamMatch) {
      const attemptId = decodeURIComponent(streamMatch[1]!);
      const relPath = url.searchParams.get("path") ?? "";
      if (!streamedByAttempt.has(attemptId)) streamedByAttempt.set(attemptId, new Map());
      streamedByAttempt.get(attemptId)!.set(relPath, rawBody);
      res.writeHead(201, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          artifact: {
            artifact_id: `art_${relPath}`,
            attempt_id: attemptId,
            relative_path: relPath,
            size_bytes: rawBody.length,
            sha256: createHash("sha256").update(rawBody).digest("hex"),
          },
        }),
      );
      return;
    }
    const artMatch = url.pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/artifacts$/);
    if (req.method === "POST" && artMatch) {
      const attemptId = decodeURIComponent(artMatch[1]!);
      const parsed = JSON.parse(rawBody.toString("utf8")) as { relative_path: string };
      if (!base64ByAttempt.has(attemptId)) base64ByAttempt.set(attemptId, new Set());
      base64ByAttempt.get(attemptId)!.add(parsed.relative_path);
      res.writeHead(201, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ artifact: { relative_path: parsed.relative_path } }));
      return;
    }
    const completeMatch = url.pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/complete$/);
    if (req.method === "POST" && completeMatch) {
      const attemptId = decodeURIComponent(completeMatch[1]!);
      completions.set(attemptId, JSON.parse(rawBody.toString("utf8")) as WorkerCompleteAttemptRequest);
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ run: { lab_run_id: `run_${attemptId}` } }));
      return;
    }
    res.writeHead(200, { "Content-Type": "application/json" });
    res.end(JSON.stringify({ attempt: { cancel_requested: false }, events: [], logs: [], stage: {} }));
  });

  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", () => resolve()));
  const addr = server.address() as { port: number };
  try {
    const adapter = new ProcessSolverTargetAdapter({ samplePeriodMs: 50 });
    const loop = createSolverRunnerLoop({
      baseUrl: `http://127.0.0.1:${addr.port}`,
      workerId: "w1",
      gpuDevices: [],
      adapter,
    });

    while (await loop.runOnce()) {
      // drain all 4 attempts
    }

    for (const attemptId of ["att_never", "att_on_fail_ok", "att_on_fail_err", "att_always"]) {
      const streamed = streamedByAttempt.get(attemptId) ?? new Map();
      const b64 = base64ByAttempt.get(attemptId) ?? new Set();
      for (const rel of [...streamed.keys(), ...b64.keys()]) {
        assert.equal(
          rel.includes("results.zarr/") || rel.includes("m.zarr/"),
          false,
          `Raw Zarr chunk '${rel}' leaked into Hub upload on ${attemptId}`,
        );
      }
    }

    assert.equal(streamedByAttempt.get("att_never")?.has("final_field.zarr.tar.zst"), false);
    assert.equal(streamedByAttempt.get("att_on_fail_ok")?.has("final_field.zarr.tar.zst"), false);
    assert.equal(streamedByAttempt.get("att_on_fail_err")?.has("final_field.zarr.tar.zst"), true);
    assert.equal(streamedByAttempt.get("att_always")?.has("final_field.zarr.tar.zst"), true);

    // Decompress final_field.zarr.tar.zst to verify valid Zstandard tar containing m.zarr metadata
    const tarZst = streamedByAttempt.get("att_always")!.get("final_field.zarr.tar.zst")!;
    const tarRaw = zstdDecompressSync(tarZst).toString("latin1");
    assert.ok(tarRaw.includes(".zarray"), "Expected .zarray inside final_field.zarr.tar.zst");

    // Pre-flight Ruling P2-R4: stages_provenance and fem_gpu_receipt forwarded to completeAttempt
    const comp = completions.get("att_always")!;
    assert.equal(comp.stages_provenance?.length, 1);
    assert.equal(comp.stages_provenance?.[0]?.stage_id, "stage_1");
    assert.equal(comp.stages_provenance?.[0]?.fem_gpu_receipt?.execution_class, "device_resident");
    assert.equal(comp.fem_gpu_receipt?.execution_class, "device_resident");
  } finally {
    await new Promise<void>((resolve) => server.close(() => resolve()));
  }
});
