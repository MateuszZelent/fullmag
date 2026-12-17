import { describe, expect, it } from "vitest";

import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import {
  createTrajectoryPostprocessingClient,
  runLocalTrajectoryTransform,
  type TrajectoryApiTransport,
  type TrajectoryPipelineSpec,
  type TrajectoryPostprocessResult,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import type {
  FolderBatchAnalysisSource,
  FolderBatchProgress,
} from "./analysisContextTypes";
import { createDerivedDatasetRegistry } from "./derivedDatasetRegistry";
import {
  generateFolderBatchPythonScript,
  runFolderBatchRecipe,
  type FolderBatchRecipeSpec,
} from "./folderBatchOrchestrator";

const SWEEP_SOURCE: FolderBatchAnalysisSource = {
  kind: "folder-batch",
  id: "folder-batch:/data/field-sweep",
  rootPath: "/data/field-sweep",
  label: "Permalloy Field Sweep",
  memberPaths: [
    "/data/field-sweep/H_010mT.zarr",
    "/data/field-sweep/H_020mT.zarr",
    "/data/field-sweep/H_030mT.zarr",
    "/data/field-sweep/H_040mT.zarr",
    "/data/field-sweep/H_050mT.zarr",
  ],
  sweepParameter: {
    name: "H",
    unit: "mT",
    values: [10, 20, 30, 40, 50],
  },
  discoveryRevision: 1,
};

const RECIPE: FolderBatchRecipeSpec = {
  array_name: "m_t",
  baseline: "mean",
  roi_crop_absorber: true,
  roi_box: [2, 10, 2, 10],
  window: "hann",
  zero_pad_factor: 1,
  component: "mz",
  operation: "temporal_fft",
  persist_to_results: false,
};

function makeFakeSpectrum(spec: TrajectoryPipelineSpec, cached: boolean): TrajectoryPostprocessResult {
  const local = runLocalTrajectoryTransform(spec);
  return {
    ...local,
    synthetic_fallback: false,
    cached,
    frequencies_hz: [5e9, 10e9, 15e9, 20e9],
    psd: [0.1, 0.4, 1.0, 0.2],
    chi_real: [0.05, 0.1, 0.0, -0.1],
    chi_imag: [0.1, 0.3, 0.9, 0.15],
  };
}

describe("FolderBatchOrchestrator (Review Focus #2)", () => {
  it("runs 5 members with concurrency=2, survives member #3 failure, assembles 4xN sweep map + overlay bundle, and registers DerivedDataset", async () => {
    let activeCount = 0;
    let peakConcurrency = 0;

    const transport: TrajectoryApiTransport = {
      async requestJson<TResponse, TBody = unknown>(
        _path: string,
        opts: { body?: TBody; signal?: AbortSignal },
      ): Promise<TResponse> {
        const spec = opts.body as TrajectoryPipelineSpec;
        activeCount++;
        peakConcurrency = Math.max(peakConcurrency, activeCount);
        await new Promise((resolve) => setTimeout(resolve, 10));
        activeCount--;

        if (spec.path.includes("H_030mT")) {
          throw new ControlRoomApiError("Corrupt Zarr chunk at H_030mT", 422);
        }
        return makeFakeSpectrum(spec, false) as TResponse;
      },
    };

    const client = createTrajectoryPostprocessingClient({ transport, sessionless: true });
    const registry = createDerivedDatasetRegistry();
    const progressEvents: FolderBatchProgress[] = [];

    const outcome = await runFolderBatchRecipe(SWEEP_SOURCE, RECIPE, {
      aggregationMode: "sweep-map",
      concurrency: 2,
      client,
      registry,
      onProgress: (p) => progressEvents.push(p),
    });

    expect(peakConcurrency).toBeLessThanOrEqual(2);
    expect(outcome.cancelled).toBe(false);
    expect(outcome.total).toBe(5);
    expect(outcome.completedRows).toHaveLength(4);
    expect(outcome.completedRows.map((r) => r.paramValue)).toEqual([10, 20, 40, 50]);
    expect(outcome.failures).toHaveLength(1);
    expect(outcome.failures[0]?.path).toBe("/data/field-sweep/H_030mT.zarr");
    expect(outcome.failures[0]?.error).toContain("Corrupt Zarr chunk");

    expect(outcome.sweepMap?.shape).toEqual([4, 4]);
    expect(outcome.sweepMap?.values.length).toBe(16);
    expect(outcome.overlayBundle?.series).toHaveLength(4);
    expect(outcome.batchPythonScript).toContain("ROI_BOX = (2, 10, 2, 10)");

    // Registered cleanly in DerivedDatasetRegistry and discoverable by FMR & Dispersion
    expect(registry.get(outcome.derivedDataset.id)).not.toBeNull();
    expect(registry.listForModule("analysis.resonance")).toHaveLength(1);
    expect(registry.listForModule("analysis.dispersion")).toHaveLength(1);
    expect(registry.getPayload(outcome.derivedDataset.payloadLeaseId)).toBe(outcome.sweepMap);
    expect(progressEvents.at(-1)?.completed).toBe(4);
    expect(progressEvents.at(-1)?.failed).toBe(1);
  });

  it("aborts immediately via AbortController without launching remaining queued members", async () => {
    const controller = new AbortController();
    const startedPaths: string[] = [];

    const transport: TrajectoryApiTransport = {
      async requestJson<TResponse, TBody = unknown>(
        _path: string,
        opts: { body?: TBody; signal?: AbortSignal },
      ): Promise<TResponse> {
        const spec = opts.body as TrajectoryPipelineSpec;
        startedPaths.push(spec.path);
        if (startedPaths.length === 1) {
          // Abort as soon as the first request starts
          controller.abort();
        }
        return new Promise<TResponse>((resolve, reject) => {
          if (opts.signal?.aborted) {
            const err = new Error("Aborted");
            err.name = "AbortError";
            reject(err);
            return;
          }
          opts.signal?.addEventListener("abort", () => {
            const err = new Error("Aborted");
            err.name = "AbortError";
            reject(err);
          });
          setTimeout(() => resolve(makeFakeSpectrum(spec, false) as TResponse), 50);
        });
      },
    };

    const client = createTrajectoryPostprocessingClient({ transport, sessionless: true });
    const registry = createDerivedDatasetRegistry();

    const outcome = await runFolderBatchRecipe(SWEEP_SOURCE, RECIPE, {
      aggregationMode: "curve-overlay",
      concurrency: 1,
      signal: controller.signal,
      client,
      registry,
    });

    expect(outcome.cancelled).toBe(true);
    expect(startedPaths).toHaveLength(1);
    expect(outcome.failures).toHaveLength(0);
    expect(outcome.completedRows).toHaveLength(0);
  });

  it("reuses SHA-256 server cache hits on second run without recomputing completed items", async () => {
    const serverCache = new Map<string, TrajectoryPostprocessResult>();
    let recomputeCount = 0;

    const transport: TrajectoryApiTransport = {
      async requestJson<TResponse, TBody = unknown>(
        _path: string,
        opts: { body?: TBody },
      ): Promise<TResponse> {
        const spec = opts.body as TrajectoryPipelineSpec;
        const key = JSON.stringify(spec);
        const existing = serverCache.get(key);
        if (existing) {
          return { ...existing, cached: true } as TResponse;
        }
        recomputeCount++;
        const computed = makeFakeSpectrum(spec, false);
        serverCache.set(key, computed);
        return computed as TResponse;
      },
    };

    const client = createTrajectoryPostprocessingClient({ transport, sessionless: true });
    const registry = createDerivedDatasetRegistry();

    const first = await runFolderBatchRecipe(SWEEP_SOURCE, RECIPE, {
      aggregationMode: "sweep-map",
      concurrency: 3,
      client,
      registry,
    });
    expect(recomputeCount).toBe(5);
    expect(first.cachedHits).toBe(0);

    const second = await runFolderBatchRecipe(SWEEP_SOURCE, RECIPE, {
      aggregationMode: "sweep-map",
      concurrency: 3,
      client,
      registry,
    });
    expect(recomputeCount).toBe(5);
    expect(second.cachedHits).toBe(5);
    expect(second.completedRows.every((r) => r.result.cached)).toBe(true);
  });

  it("rejects synthetic fallback rows on read failure and leaves NaN outside narrower Nyquist frequency support", async () => {
    const twoDtSource: FolderBatchAnalysisSource = {
      kind: "folder-batch",
      id: "folder-batch:/data/mixed-dt",
      rootPath: "/data/mixed-dt",
      label: "Mixed dt Sweep",
      memberPaths: [
        "/data/mixed-dt/H_010mT.zarr",
        "/data/mixed-dt/H_020mT.zarr",
        "/data/mixed-dt/H_030mT.zarr",
      ],
      sweepParameter: { name: "H", unit: "mT", values: [10, 20, 30] },
      discoveryRevision: 1,
    };

    const transport: TrajectoryApiTransport = {
      async requestJson<TResponse, TBody = unknown>(
        _path: string,
        opts: { body?: TBody },
      ): Promise<TResponse> {
        const spec = opts.body as TrajectoryPipelineSpec;
        if (spec.path.includes("H_030mT")) {
          throw new ControlRoomApiError("Missing trajectory", 404);
        }
        const base = makeFakeSpectrum(spec, false);
        if (spec.path.includes("H_010mT")) {
          // Narrower Nyquist support: 0..10 GHz
          return {
            ...base,
            frequencies_hz: [0, 5e9, 10e9],
            psd: [0.1, 0.8, 0.4],
          } as TResponse;
        }
        // Wider Nyquist support: 0..20 GHz
        return {
          ...base,
          frequencies_hz: [0, 5e9, 10e9, 15e9, 20e9],
          psd: [0.05, 0.2, 0.9, 0.3, 0.1],
        } as TResponse;
      },
    };

    // Even if a client has fallbackToLocal enabled, synthetic rows must be excluded from sweepMap
    const client = createTrajectoryPostprocessingClient({
      transport,
      sessionless: true,
      fallbackToLocal: true,
    });
    const registry = createDerivedDatasetRegistry();
    const outcome = await runFolderBatchRecipe(twoDtSource, RECIPE, {
      aggregationMode: "sweep-map",
      concurrency: 2,
      client,
      registry,
    });

    expect(outcome.completedRows).toHaveLength(2);
    expect(outcome.failures).toHaveLength(1);
    expect(outcome.failures[0]?.path).toContain("H_030mT");
    expect(outcome.sweepMap?.shape).toEqual([2, 5]);
    // Row 0 (narrower Nyquist 0..10 GHz) has finite values on [0, 5, 10] GHz and NaN at 15, 20 GHz (no flat tail)
    const vals = outcome.sweepMap!.values;
    expect(vals[0]).toBeCloseTo(0.1, 6);
    expect(vals[1]).toBeCloseTo(0.8, 6);
    expect(vals[2]).toBeCloseTo(0.4, 6);
    expect(Number.isNaN(vals[3]!)).toBe(true);
    expect(Number.isNaN(vals[4]!)).toBe(true);
    // Row 1 (wider Nyquist 0..20 GHz) has all 5 values finite
    expect(vals[8]).toBeCloseTo(0.3, 6);
    expect(vals[9]).toBeCloseTo(0.1, 6);
  });

  it("executes batch Python FFT with 10 ps from a nested Zarr table", async ({ skip }) => {
    const { execFileSync, spawnSync } = await import("node:child_process");
    if (spawnSync("python3", ["-c", "import zarr"]).status !== 0) skip();
    const { mkdtempSync, rmSync } = await import("node:fs");
    const { tmpdir } = await import("node:os");
    const { join } = await import("node:path");
    const tmp = mkdtempSync(join(tmpdir(), "fullmag-stage-zarr-"));
    const member = join(tmp, "results.zarr");
    try {
      execFileSync("python3", ["-c", `
import numpy as np, zarr
nt = 10000
dt = 1e-11
t = np.arange(nt) * dt
root = zarr.open(${JSON.stringify(member)}, mode="w", zarr_version=2)
stage = root.create_group("stages/stage_0001_ringdown")
table = stage.array("table", np.column_stack((np.arange(nt), t)), chunks=(nt, 2))
table.attrs["quantities"] = ["step", "t"]
fields = stage.create_group("fields")
wave = np.cos(2 * np.pi * 7.8e9 * t) + 0.6 * np.cos(2 * np.pi * 10.39e9 * t)
data = np.column_stack((0*t, 0*t, 0*t, 0*t, wave, 2*wave))
m = fields.array("m", data, chunks=(nt, 6))
m.attrs["dt_s"] = 1e-12
m.attrs["provenance"] = {"execution_engine": "fem_native_gpu"}
`]);
      const script = generateFolderBatchPythonScript({
        kind: "folder-batch", id: "batch:fem-stage", rootPath: tmp, label: "FEM stage",
        memberPaths: [member], discoveryRevision: 1,
      }, {
        operation: "temporal_fft", component: "mz", baseline: "mean", window: "rect",
        zero_pad_factor: 1, roi_crop_absorber: false, persist_to_results: false,
      }, "curve-overlay");
      const result = execFileSync("python3", ["-c", script + `
idx = np.argsort(results[0]["psd"])[-2:]
print(",".join(str(f) for f in results[0]["freqs_hz"][idx]))
`], { encoding: "utf8" }).trim().split("\n").at(-1)?.split(",").map(Number);
      expect(result?.[0]).toBeCloseTo(10.39e9, -1);
      expect(result?.[1]).toBeCloseTo(7.8e9, -1);
    } finally {
      rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("executes generated folder batch Python script on real HDF5 fixtures for dispersion_1d and transverse temporal_fft", async () => {
    const { execFileSync } = await import("node:child_process");
    const { mkdtempSync, rmSync } = await import("node:fs");
    const { tmpdir } = await import("node:os");
    const path = await import("node:path");

    const tmpDir = mkdtempSync(path.join(tmpdir(), "fullmag-batch-py-"));
    try {
      const m1 = path.join(tmpDir, "H_010mT.h5");
      const m2 = path.join(tmpDir, "H_020mT.h5");
      execFileSync(
        "python3",
        [
          "-c",
          `
import h5py, numpy as np
nt, nx, ny = 64, 32, 2
dt, dx = 2e-12, 5e-9
t = np.arange(nt) * dt
x = np.arange(nx) * dx
k0 = 2 * np.pi * 4 / (nx * dx)
f0 = 5 / (nt * dt)
for p, axis in [(${JSON.stringify(m1)}, "x"), (${JSON.stringify(m2)}, "z")]:
    m = np.zeros((nt, nx, ny, 1, 3), dtype=np.float64)
    arg = k0 * x[None, :, None, None] - 2 * np.pi * f0 * t[:, None, None, None]
    if axis == "x":
        m[..., 0] = 1.0
        m[..., 1] = 0.2 * np.cos(arg)
        m[..., 2] = 0.2 * np.sin(arg)
    else:
        m[..., 0] = 0.2 * np.cos(arg)
        m[..., 1] = 0.2 * np.sin(arg)
        m[..., 2] = 1.0
    with h5py.File(p, "w") as f:
        ds = f.create_dataset("m_t", data=m)
        ds.attrs["dt_s"] = dt
        ds.attrs["cell_size_m"] = [dx, dx, dx]
        f.create_dataset("time_s", data=t)
`,
        ],
        { encoding: "utf8" },
      );

      const batchSource: FolderBatchAnalysisSource = {
        kind: "folder-batch",
        id: `folder-batch:${tmpDir}`,
        rootPath: tmpDir,
        label: "HDF5 Batch Test",
        memberPaths: [m1, m2],
        sweepParameter: { name: "H", unit: "mT", values: [10, 20] },
        discoveryRevision: 1,
      };

      // 1. Batch dispersion_1d must actually compute S(k, f) peaking at (+k0, +f0), NOT temporal rfft
      const dispScript = generateFolderBatchPythonScript(
        batchSource,
        {
          array_name: "m_t",
          baseline: "mean",
          roi_crop_absorber: false,
          window: "rect",
          zero_pad_factor: 1,
          component: "transverse",
          operation: "dispersion_1d",
          persist_to_results: false,
        },
        "sweep-map",
      );
      const dispOut = execFileSync(
        "python3",
        [
          "-c",
          `${dispScript}\nimport json\nr0, r1 = results[0], results[1]\nidx0 = int(np.argmax(r0["skf"]))\nnk = r0["skf"].shape[1]\nprint(json.dumps({"has_skf": "skf" in r0, "k_peak": float(r0["k_rad_per_m"][idx0 % nk]), "f_peak": float(r0["freqs_hz"][idx0 // nk]), "rot_rel_diff": float(np.max(np.abs(r0["psd"] - r1["psd"])) / max(float(np.max(r0["psd"])), 1e-30))}))`,
        ],
        { encoding: "utf8" },
      ).trim();
      const parsed = JSON.parse(dispOut) as {
        has_skf: boolean;
        k_peak: number;
        f_peak: number;
        rot_rel_diff: number;
      };
      const expectedK0 = (2 * Math.PI * 4) / (32 * 5e-9);
      const expectedF0 = 5 / (64 * 2e-12);
      expect(parsed.has_skf).toBe(true);
      expect(parsed.k_peak).toBeCloseTo(expectedK0, -5);
      expect(parsed.f_peak).toBeCloseTo(expectedF0, -6);
      // Transverse basis across m0=x (member 0) and m0=z (member 1) must be rotationally invariant!
      expect(parsed.rot_rel_diff).toBeLessThan(1e-6);
    } finally {
      rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it("skips registry.register and preserves existing cache budget payloads when shouldCommitResult returns false", async () => {
    const registry = createDerivedDatasetRegistry({ maxPayloadBytes: 512 });
    const existing = registry.register({
      cacheKey: "existing-a2",
      label: "A@2 Result",
      parentSourceId: "folder-batch:/a2",
      parentSourceKind: "folder-batch",
      datasetKind: "folder_sweep_map",
      recipe: {
        kind: "folder-batch",
        spec: { ...RECIPE, path: "/a2/m0.zarr" },
        aggregationMode: "sweep-map",
      },
      payload: new Float64Array(48),
    });
    expect(registry.getPayload(existing.payloadLeaseId)).toBeDefined();

    const transport: TrajectoryApiTransport = {
      async requestJson<TResponse, TBody = unknown>(
        _path: string,
        opts: { body?: TBody },
      ): Promise<TResponse> {
        return makeFakeSpectrum(opts.body as TrajectoryPipelineSpec, false) as TResponse;
      },
    };
    const client = createTrajectoryPostprocessingClient({ transport, sessionless: true });

    const outcome = await runFolderBatchRecipe(SWEEP_SOURCE, RECIPE, {
      aggregationMode: "sweep-map",
      concurrency: 1,
      client,
      registry,
      shouldCommitResult: () => false,
    });

    expect(outcome.committed).toBe(false);
    expect(registry.listAll().map((d) => d.id)).toEqual([existing.id]);
    expect(registry.getPayload(existing.payloadLeaseId)).toBeDefined();
  });
});
