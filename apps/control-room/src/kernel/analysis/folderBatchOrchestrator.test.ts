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
});
