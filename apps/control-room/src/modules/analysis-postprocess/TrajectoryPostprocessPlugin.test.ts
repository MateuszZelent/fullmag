import { describe, expect, it, vi } from "vitest";

import { resolveSpatialFieldDataFromPayload } from "@/modules/analysis-plots/components/spatialModeViewerModel";

import {
  createAnalysisContextStore,
  createAnalysisPersistenceAdapter,
  createAnalyzeModuleRegistry,
  createDerivedDatasetRegistry,
  type AnalysisPersistenceAdapter,
  type FolderBatchAnalysisSource,
  type FolderBatchProgress,
  type OpenAnalyzeForSourceLayoutLike,
  type StandaloneFileAnalysisSource,
} from "@/kernel/analysis";
import { SESSIONS_PATH } from "@/kernel/api/apiPaths";
import type { LiveStatusResource, SessionListResource } from "@/kernel/api/apiTypes";
import { ControlRoomApi, ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import { createCommandSessionScopeSource } from "@/kernel/commands/commandSessionScopeSource";
import { ResourceRuntimeStore } from "@/kernel/resources/ResourceRuntimeStore";
import { sessionRequestScopeKey } from "@/kernel/resources/sessionResourceIdentity";
import { SESSION_STATUS_RESOURCE_KEY } from "@/kernel/resources/useSessionStatus";
import {
  createTrajectoryPostprocessingClient,
  runLocalTrajectoryTransform,
  type AnalysisSidecarDocument,
  type TrajectoryApiTransport,
  type TrajectoryFolderScanRequest,
  type TrajectoryFolderScanResponse,
  type TrajectoryInspectRequest,
  type TrajectoryInspectResponse,
  type TrajectoryPipelineSpec,
  type TrajectoryPostprocessResult,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import timeDomainLegacyPublic, {
  DEPRECATED_TIME_DOMAIN_MODULE_ID,
  POSTPROCESS_MODULE_METADATA as FORWARDED_METADATA,
  REPLACEMENT_POSTPROCESS_MODULE_ID,
} from "@/modules/analysis-time-domain/public";

import { OPTIONAL_ANALYZE_MANIFESTS } from "./optionalPluginsCatalog";
import {
  formatTrajectoryFormatChip,
  POSTPROCESS_MODULE_ID,
  POSTPROCESS_MODULE_METADATA,
  POSTPROCESS_OPERATIONS,
} from "./postprocessMetadata";
import {
  createPostprocessWorkspaceController,
  formatFrequencyGHz,
  formatScientificNumber,
  isActiveSimulationPartialSource,
} from "./postprocessWorkspaceStore";

function buildTwoPeakSpaceTime2D(): {
  readonly nt: number;
  readonly nx: number;
  readonly ny: number;
  readonly dx_m: number;
  readonly dy_m: number;
  readonly dt_s: number;
  readonly values: Float64Array;
} {
  const nt = 256;
  const nx = 16;
  const ny = 16;
  const dt_s = 2e-12;
  const dx_m = 4e-9;
  const dy_m = 4e-9;
  const values = new Float64Array(nt * ny * nx);
  const f1 = 12.5e9;
  const f2 = 28.0e9;

  for (let t = 0; t < nt; t++) {
    const time = t * dt_s;
    const c1 = Math.cos(2 * Math.PI * f1 * time);
    const c2 = Math.cos(2 * Math.PI * f2 * time);
    for (let y = 0; y < ny; y++) {
      const v = (y + 0.5) / ny;
      for (let x = 0; x < nx; x++) {
        const u = (x + 0.5) / nx;
        const m1 = Math.sin(Math.PI * u) * Math.sin(Math.PI * v);
        const m2 = (0.55 + 0.45 * Math.cos(2 * Math.PI * u)) * Math.sin(Math.PI * v);
        values[(t * ny + y) * nx + x] = 0.05 + 0.45 * m1 * c1 + 0.35 * m2 * c2;
      }
    }
  }
  return { nt, nx, ny, dx_m, dy_m, dt_s, values };
}

function buildFakeInspectResponse(path: string): TrajectoryInspectResponse {
  const nt = 256;
  const dt_s = 2e-12;
  const time_s_preview = Array.from({ length: nt }, (_, i) => i * dt_s);
  const mx = time_s_preview.map(() => 0.99);
  const my = time_s_preview.map((t) => 0.05 * Math.sin(2 * Math.PI * 12.5e9 * t));
  const mz = time_s_preview.map((t) => 0.06 * Math.cos(2 * Math.PI * 12.5e9 * t));
  return {
    format: path.endsWith(".h5") ? "hdf5" : "zarr_v3",
    path,
    selected_array: path.endsWith(".h5") ? "/fields/m_t" : "m_t",
    arrays: [
      {
        name: path.endsWith(".h5") ? "/fields/m_t" : "m_t",
        shape: [nt, 16, 16, 2, 3],
        chunks: [32, 16, 16, 2, 3],
        dtype: "float32",
        size_bytes: nt * 16 * 16 * 2 * 3 * 4,
      },
    ],
    dt_s,
    uniform_sampling: true,
    nyquist_hz: 0.5 / dt_s,
    k_max_rad_per_m: Math.PI / 4e-9,
    cell_size_m: [4e-9, 4e-9, 5e-9],
    time_s_preview,
    mean_m_preview: [mx, my, mz],
  };
}

describe("TrajectoryPostprocessPlugin (Task 6)", () => {
  it("inspects trajectory metadata < 50 ms, detects Partial (running) active-study status, and formats scientific units with Unicode minus", async () => {
    let clock = 100;
    const transport: TrajectoryApiTransport = {
      async requestJson<TResponse, TBody = unknown>(
        path: string,
        opts: { body?: TBody },
      ): Promise<TResponse> {
        if (path.endsWith("/inspect")) {
          const req = opts.body as TrajectoryInspectRequest;
          clock += 12;
          return buildFakeInspectResponse(req.path) as TResponse;
        }
        throw new Error(`Unexpected path: ${path}`);
      },
    };

    const client = createTrajectoryPostprocessingClient({ transport, sessionless: true });
    const context = createAnalysisContextStore({
      activeSource: {
        kind: "active-study",
        id: "active-study:run-42",
        sessionId: "sess-1",
        runId: "run-42",
        status: "running",
        label: "Active Ringdown Run",
        discretization: "fdm",
      },
    });
    const controller = createPostprocessWorkspaceController({
      analysisContext: context,
      client,
      nowMs: () => clock,
    });

    const meta = await controller.inspectTrajectoryPath("/data/ringdown.zarr");
    expect(meta).not.toBeNull();
    expect(meta?.format).toBe("zarr_v3");
    expect(meta?.uniform_sampling).toBe(true);
    expect(controller.get().inspectElapsedMs).toBeLessThan(50);
    expect(isActiveSimulationPartialSource(context.get().activeSource)).toBe(true);
    expect(formatTrajectoryFormatChip("hdf5")).toBe("HDF5 (.h5)");
    expect(formatScientificNumber(-12.34, 2)).toBe("\u221212.34");
    expect(formatFrequencyGHz(14.5e9)).toBe("14.50\u2009GHz");
  });

  it("runs single-file temporal_fft with Space->Plot roi_box sync, loads TrajectoryModeSlice2D on peak click, and emits exact Python (zarr/h5py)", async () => {
    const spaceTime2D = buildTwoPeakSpaceTime2D();
    const receivedSpecs: TrajectoryPipelineSpec[] = [];

    const transport: TrajectoryApiTransport = {
      async requestJson<TResponse, TBody = unknown>(
        path: string,
        opts: { body?: TBody },
      ): Promise<TResponse> {
        if (path.endsWith("/inspect")) {
          const req = opts.body as TrajectoryInspectRequest;
          return buildFakeInspectResponse(req.path) as TResponse;
        }
        if (path.endsWith("/run")) {
          const spec = opts.body as TrajectoryPipelineSpec;
          receivedSpecs.push(spec);
          return runLocalTrajectoryTransform(spec, { spaceTime2D }) as TResponse;
        }
        throw new Error(`Unexpected path: ${path}`);
      },
    };

    const standalone: StandaloneFileAnalysisSource = {
      kind: "standalone-file",
      id: "standalone-file:/data/py_disk.zarr",
      path: "/data/py_disk.zarr",
      format: "zarr_v3",
      label: "py_disk.zarr",
    };

    const context = createAnalysisContextStore({
      activeSource: standalone,
      splitMode: "solo",
    });
    const registry = createDerivedDatasetRegistry();
    const client = createTrajectoryPostprocessingClient({ transport, sessionless: true });
    const controller = createPostprocessWorkspaceController({
      analysisContext: context,
      derivedRegistry: registry,
      client,
    });

    await controller.inspectTrajectoryPath(standalone.path);

    // Space -> Plot ROI brush updates analysisContextStore.focus.roiBox -> synced into spec.roi_box
    context.patchFocus({ roiBox: [2, 10, 3, 11] });
    controller.syncFromAnalysisContext();
    expect(controller.get().spec.roi_box).toEqual([2, 10, 3, 11]);

    // Configure window, baseline, zero-pad, and time slice
    controller.updateSpec({
      t_start_s: 2e-11,
      t_end_s: 4.6e-10,
      baseline: "mean",
      window: "blackman_harris",
      zero_pad_factor: 4,
      operation: "temporal_fft",
      persist_to_results: false,
    });

    const outcome = await controller.runSinglePipeline();
    expect(outcome).not.toBeNull();
    expect(outcome?.derivedDataset.datasetKind).toBe("fmr_spectrum");
    expect(registry.listForModule("analysis.resonance")).toHaveLength(1);
    expect(outcome?.result.peaks.length).toBeGreaterThanOrEqual(2);
    expect(outcome?.result.mode_slice_2d?.nx).toBe(8);
    expect(outcome?.result.mode_slice_2d?.ny).toBe(8);

    // Click peak #2 -> fetches TrajectoryModeSlice2D at peak #2 frequency and loads ActiveResultFieldRef
    const peak2 = outcome!.result.peaks[1]!;
    const fieldRef = await controller.selectTemporalFftPeak(1);
    expect(fieldRef).not.toBeNull();
    expect(fieldRef?.sourceKind).toBe("trajectory-mode-slice");
    expect(fieldRef?.modeSlice2D?.nx).toBe(8);
    expect(fieldRef?.modeSlice2D?.ny).toBe(8);
    expect(fieldRef?.frequencyHz).toBeCloseTo(peak2.frequency_hz, -5);
    expect(context.get().activeResultFieldRef?.id).toBe(fieldRef?.id);
    expect(context.get().splitMode).toBe("split-2d");

    // Verify reproducible Python (zarr/h5py) script includes exact pipeline params & roi_box
    const pyScript = controller.getSinglePythonScript();
    expect(pyScript).toContain("import zarr");
    expect(pyScript).toContain("2:10, 3:11");
    expect(pyScript).toContain("blackmanharris");
    expect(pyScript).toContain("nt * 4");
    expect(receivedSpecs.some((s) => s.roi_box?.[0] === 2 && s.roi_box?.[3] === 11)).toBe(
      true,
    );
  });

  it("opens a peak as a FEM mesh mode with the spectrum's pinned recipe", async () => {
    const path = "/data/results.zarr";
    const array = "stages/stage_0001_ringdown/fields/m";
    const mesh: import("@/shared/domain/analysis/trajectoryPostprocessingApi").TrajectoryFemMode = {
      field: {
        componentCount: 3, dtype: "complex128", grid: [4, 1, 1], pointCount: 4,
        quantityId: "trajectory/mode", valueCount: 24, nodeIndices: Uint32Array.of(0, 1, 2, 3),
        values: Float64Array.from([1, 0, 0, 0, 0, 0, 2, -1, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0]),
      },
      topology: {
        nodeCount: 5, positions: Float64Array.of(0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, -2),
        cellCount: 2, cellOffsets: Uint32Array.of(0, 4, 8),
        cellNodes: Uint32Array.of(0, 1, 2, 3, 0, 2, 1, 4),
        indices: Uint32Array.of(0, 1, 2, 3, 0, 2, 1, 4),
        cellTypes: Uint8Array.of(1, 1), elementMarkers: Uint32Array.of(1, 0),
        cellMarkers: Uint32Array.of(1, 0),
      } as import("@/kernel/api/codecs/types").DecodedTopology,
    };
    const fetchFemTrajectoryMode = vi.fn(async (_spec: TrajectoryPipelineSpec) => mesh);
    const client = {
      ...createTrajectoryPostprocessingClient({ sessionless: true }),
      inspectTrajectory: async () => ({
        ...buildFakeInspectResponse(path), selected_array: array, axis_order: "fem_nodal",
        time_sampling_method: "stage_table", dt_s: 10e-12,
      }),
      runTrajectoryPipeline: async (spec: TrajectoryPipelineSpec) => ({
        ...runLocalTrajectoryTransform(spec, { spaceTime2D: buildTwoPeakSpaceTime2D() }),
        synthetic_fallback: false, fem_nodal: true, mode_slice_2d: undefined, mode_volumes_3d: undefined,
      }),
      fetchFemTrajectoryMode,
    };
    const context = createAnalysisContextStore({ splitMode: "solo" });
    const registry = createDerivedDatasetRegistry();
    const controller = createPostprocessWorkspaceController({ analysisContext: context, client, derivedRegistry: registry });
    await controller.inspectTrajectoryPath(path);
    expect(controller.get().spec.t_end_s).toBeNull();
    controller.updateSpec({ window: "hann", persist_to_results: false });
    const result = await controller.runSinglePipeline();
    expect(result?.result.peaks.length).toBeGreaterThan(0);
    controller.updateSpec({ window: "rect" });
    const ref = await controller.selectTemporalFftPeak(0);
    expect(fetchFemTrajectoryMode).toHaveBeenCalledWith(
      expect.objectContaining({ path, array_name: array, window: "hann", roi_crop_absorber: false,
        focus_frequency_hz: result?.result.peaks[0]?.frequency_hz, focus_frequencies_hz: [] }),
      expect.anything(),
    );
    expect(ref?.discretization).toBe("fem");
    expect(context.get().splitMode).toBe("split-3d");
    const rendered = resolveSpatialFieldDataFromPayload(registry.getPayload(ref!.payloadLeaseId!), ref);
    expect(rendered?.kind).toBe("fem-surface");
    if (rendered?.kind === "fem-surface") {
      expect(rendered.positions.length).toBe(12);
      const nodes = Array.from(rendered.vector.imX, (imaginary, i) => ({
        x: rendered.positions[i * 3],
        imaginary,
      }));
      expect(nodes.filter(({ imaginary }) => imaginary !== 0)).toEqual([{ x: 1, imaginary: -1 }]);
    }
    expect(controller.getSinglePythonScript()).toContain('key(stage, "table")');
  });

  it("chains dispersion_3d output as dsf_3d DerivedDataset into analysis.dispersion via openAnalyzeForSource", async () => {
    const transport: TrajectoryApiTransport = {
      async requestJson<TResponse, TBody = unknown>(
        path: string,
        opts: { body?: TBody },
      ): Promise<TResponse> {
        if (path.endsWith("/run")) {
          const spec = opts.body as TrajectoryPipelineSpec;
          return {
            ...runLocalTrajectoryTransform(spec),
            synthetic_fallback: false,
          } as TResponse;
        }
        throw new Error(`Unexpected path: ${path}`);
      },
    };

    const standalone: StandaloneFileAnalysisSource = {
      kind: "standalone-file",
      id: "standalone-file:/data/waveguide_3d.h5",
      path: "/data/waveguide_3d.h5",
      format: "hdf5",
      label: "waveguide_3d.h5",
    };

    const context = createAnalysisContextStore({
      activeSource: standalone,
      activeModuleId: POSTPROCESS_MODULE_ID,
    });
    const registry = createDerivedDatasetRegistry();
    const layoutCalls: string[] = [];
    const layout: OpenAnalyzeForSourceLayoutLike = {
      setActiveViewportMainModule(moduleId: string) {
        layoutCalls.push(moduleId);
      },
    };
    const client = createTrajectoryPostprocessingClient({ transport, sessionless: true });
    const controller = createPostprocessWorkspaceController({
      analysisContext: context,
      derivedRegistry: registry,
      client,
      openAnalyzeDeps: { layout },
    });

    controller.updateSpec({
      path: standalone.path,
      operation: "dispersion_3d",
      window: "kaiser",
      zero_pad_factor: 2,
      roi_box: [4, 24, 4, 24],
      persist_to_results: false,
    });

    const runOutcome = await controller.runSinglePipeline();
    expect(runOutcome).not.toBeNull();
    expect(runOutcome?.derivedDataset.datasetKind).toBe("dsf_3d");
    expect(registry.listForModule("analysis.dispersion")).toHaveLength(1);

    const openOutcome = await controller.openInTargetModule("analysis.dispersion");
    expect(openOutcome?.moduleId).toBe("analysis.dispersion");
    expect(context.get().activeModuleId).toBe("analysis.dispersion");
    expect(context.get().activeDerivedDatasetId).toBe(runOutcome?.derivedDataset.id);
    expect(context.get().focus?.roiBox).toEqual([4, 24, 4, 24]);
    expect(layoutCalls).toEqual(["analysis-plots"]);

    // Verify HDF5 Python export uses h5py
    expect(controller.getSinglePythonScript()).toContain("import h5py");
  });

  it("scans folder, edits sweep parameter, runs Folder Batch sweep-map surviving partial failure with SHA-256 cache hits, and chains to FMR", async () => {
    const serverCache = new Map<string, TrajectoryPostprocessResult>();
    const scanResponse: TrajectoryFolderScanResponse = {
      root_path: "/data/field-sweep",
      members: [
        { path: "/data/field-sweep/H_010mT.zarr", name: "H_010mT.zarr", kind: "trajectory", format: "zarr_v3", size_bytes: 1024, sweep_value: 10 },
        { path: "/data/field-sweep/H_020mT.zarr", name: "H_020mT.zarr", kind: "trajectory", format: "zarr_v3", size_bytes: 1024, sweep_value: 20 },
        { path: "/data/field-sweep/H_030mT.zarr", name: "H_030mT.zarr", kind: "trajectory", format: "zarr_v3", size_bytes: 1024, sweep_value: 30 },
        { path: "/data/field-sweep/H_040mT.zarr", name: "H_040mT.zarr", kind: "trajectory", format: "zarr_v3", size_bytes: 1024, sweep_value: 40 },
        { path: "/data/field-sweep/H_050mT.zarr", name: "H_050mT.zarr", kind: "trajectory", format: "zarr_v3", size_bytes: 1024, sweep_value: 50 },
      ],
      detected_sweep: {
        name: "H",
        unit: "mT",
        source: "filename",
        values: [10, 20, 30, 40, 50],
      },
      warnings: [],
    };

    const transport: TrajectoryApiTransport = {
      async requestJson<TResponse, TBody = unknown>(
        path: string,
        opts: { body?: TBody },
      ): Promise<TResponse> {
        if (path.endsWith("/scan-folder")) {
          const req = opts.body as TrajectoryFolderScanRequest;
          expect(req.folder_path).toBe("/data/field-sweep");
          return scanResponse as TResponse;
        }
        if (path.endsWith("/inspect")) {
          const req = opts.body as TrajectoryInspectRequest;
          return buildFakeInspectResponse(req.path) as TResponse;
        }
        if (path.endsWith("/run")) {
          const spec = opts.body as TrajectoryPipelineSpec;
          if (spec.path.includes("H_030mT")) {
            throw new ControlRoomApiError("Corrupt Zarr chunk in H_030mT", 422);
          }
          const cacheKey = JSON.stringify(spec);
          const existing = serverCache.get(cacheKey);
          if (existing) {
            return { ...existing, cached: true } as TResponse;
          }
          const computed: TrajectoryPostprocessResult = {
            ...runLocalTrajectoryTransform(spec),
            synthetic_fallback: false,
            cached: false,
            frequencies_hz: [5e9, 10e9, 15e9, 20e9],
            psd: [0.1, 0.35, 1.0, 0.2],
            chi_real: [0.02, 0.08, 0.0, -0.05],
            chi_imag: [0.05, 0.25, 0.9, 0.1],
          };
          serverCache.set(cacheKey, computed);
          return computed as TResponse;
        }
        throw new Error(`Unexpected path: ${path}`);
      },
    };

    const context = createAnalysisContextStore();
    const registry = createDerivedDatasetRegistry();
    const client = createTrajectoryPostprocessingClient({ transport, sessionless: true });
    const controller = createPostprocessWorkspaceController({
      analysisContext: context,
      derivedRegistry: registry,
      client,
    });

    const scanned = await controller.scanFolder("/data/field-sweep");
    expect(scanned?.kind).toBe("folder-batch");
    expect(scanned?.memberPaths).toHaveLength(5);

    // Edit detected sweep parameter name, unit, and first member's value
    controller.updateBatchSweepParameter({ name: "B_ext", unit: "mT" });
    controller.updateBatchMemberValue(0, "12.5");
    controller.updateSpec({ roi_box: [2, 12, 2, 12], persist_to_results: false });

    const progressSnapshots: FolderBatchProgress[] = [];
    const unsub = controller.subscribe(() => {
      const p = controller.get().batchProgress;
      if (p) progressSnapshots.push(p);
    });

    const firstBatch = await controller.runBatchRecipe({
      aggregationMode: "sweep-map",
      concurrency: 2,
    });
    unsub();

    expect(firstBatch).not.toBeNull();
    expect(firstBatch?.cancelled).toBe(false);
    expect(firstBatch?.completedRows).toHaveLength(4);
    expect(firstBatch?.completedRows.map((r) => r.paramValue)).toEqual([
      12.5, 20, 40, 50,
    ]);
    expect(firstBatch?.failures).toHaveLength(1);
    expect(firstBatch?.failures[0]?.name).toBe("H_030mT.zarr");
    expect(firstBatch?.sweepMap?.shape).toEqual([4, 4]);
    expect(firstBatch?.sweepMap?.sweepParamName).toBe("B_ext");
    expect(firstBatch?.cachedHits).toBe(0);
    expect(progressSnapshots.at(-1)?.completed).toBe(4);
    expect(progressSnapshots.at(-1)?.failed).toBe(1);

    // Second run hits SHA-256 server cache for all 4 valid files
    const secondBatch = await controller.runBatchRecipe({
      aggregationMode: "sweep-map",
      concurrency: 2,
    });
    expect(secondBatch?.cachedHits).toBe(4);

    // 1-click "Open in FMR" chains folder_sweep_map DerivedDataset cleanly
    const fmrOutcome = await controller.openInTargetModule("analysis.resonance", {
      useBatchResult: true,
    });
    expect(fmrOutcome?.moduleId).toBe("analysis.resonance");
    expect(context.get().activeModuleId).toBe("analysis.resonance");
    expect(context.get().activeDerivedDatasetId).toBe(
      secondBatch?.derivedDataset.id,
    );

    // Batch Python script reflects edited sweep parameter & roi_box
    const batchPy = controller.getFolderBatchPythonScript();
    expect(batchPy).toContain('SWEEP_PARAM = "B_ext"');
    expect(batchPy).toContain("ROI_BOX = (2, 12, 2, 12)");
  });

  it("cancels an in-flight Folder Batch cleanly via AbortController and persists/restores recipes via AnalysisPersistenceAdapter", async () => {
    const startedPaths: string[] = [];
    let sidecarDoc: AnalysisSidecarDocument = { schema_version: "1", records: [] };

    const batchSource: FolderBatchAnalysisSource = {
      kind: "folder-batch",
      id: "folder-batch:/data/cancel-sweep",
      rootPath: "/data/cancel-sweep",
      label: "Cancel Sweep",
      memberPaths: [
        "/data/cancel-sweep/run_1.zarr",
        "/data/cancel-sweep/run_2.zarr",
        "/data/cancel-sweep/run_3.zarr",
      ],
      sweepParameter: { name: "J", unit: "GA/m^2", values: [1, 2, 3] },
      discoveryRevision: 1,
    };

    let releaseTrigger: (() => void) | null = null;
    const firstStarted = new Promise<void>((resolve) => {
      releaseTrigger = resolve;
    });

    const transport: TrajectoryApiTransport = {
      async requestJson<TResponse, TBody = unknown>(
        _path: string,
        opts: { body?: TBody; signal?: AbortSignal },
      ): Promise<TResponse> {
        const spec = opts.body as TrajectoryPipelineSpec;
        startedPaths.push(spec.path);
        releaseTrigger?.();
        return new Promise<TResponse>((resolve, reject) => {
          const onAbort = () => {
            const err = new Error("Aborted");
            err.name = "AbortError";
            reject(err);
          };
          if (opts.signal?.aborted) {
            onAbort();
            return;
          }
          opts.signal?.addEventListener("abort", onAbort, { once: true });
          setTimeout(() => resolve(runLocalTrajectoryTransform(spec) as TResponse), 100);
        });
      },
    };

    const persistence: AnalysisPersistenceAdapter = createAnalysisPersistenceAdapter(
      "folder-sidecar",
      {
        getSidecar: async () => sidecarDoc,
        putSidecar: async (_folder, doc) => {
          sidecarDoc = doc;
          return doc;
        },
      },
    );

    const context = createAnalysisContextStore({ activeSource: batchSource });
    const registry = createDerivedDatasetRegistry();
    const client = createTrajectoryPostprocessingClient({ transport, sessionless: true });
    const controller = createPostprocessWorkspaceController({
      analysisContext: context,
      derivedRegistry: registry,
      client,
      persistenceFactory: () => persistence,
    });
    controller.syncFromAnalysisContext();
    controller.updateSpec({
      window: "kaiser",
      zero_pad_factor: 4,
      roi_box: [1, 8, 1, 8],
      persist_to_results: false,
    });
    controller.setBatchAggregationMode("curve-overlay");

    // Launch batch and cancel as soon as first member starts
    const batchPromise = controller.runBatchRecipe({ concurrency: 1 });
    await firstStarted;
    controller.cancelBatchRecipe();

    const cancelledOutcome = await batchPromise;
    expect(cancelledOutcome?.cancelled).toBe(true);
    expect(startedPaths).toHaveLength(1);
    expect(cancelledOutcome?.completedRows).toHaveLength(0);

    // Save recipe via AnalysisPersistenceAdapter (.fullmag-analysis.json sidecar)
    const saved = await controller.saveCurrentRecipe({
      label: "Kaiser 4x Overlay Recipe",
      mode: "folder-batch",
    });
    expect(saved).not.toBeNull();
    expect(sidecarDoc.records).toHaveLength(1);
    expect(sidecarDoc.records[0]?.label).toBe("Kaiser 4x Overlay Recipe");

    // Mutate state, reload saved recipes, and apply saved recipe back
    controller.updateSpec({ window: "rect", zero_pad_factor: 1, roi_box: null });
    controller.setBatchAggregationMode("sweep-map");
    const loaded = await controller.loadSavedRecipes(batchSource);
    expect(loaded).toHaveLength(1);
    controller.applySavedRecipe(loaded[0]!);
    expect(controller.get().spec.window).toBe("kaiser");
    expect(controller.get().spec.zero_pad_factor).toBe(4);
    expect(controller.get().spec.roi_box).toEqual([1, 8, 1, 8]);
    expect(controller.get().batchAggregationMode).toBe("curve-overlay");
  });

  it("registers OPTIONAL_ANALYZE_MANIFESTS in ANALYZE_MODULE_REGISTRY, toggles them on, and lazily loads real AnalyzeModulePlugin implementations", async () => {
    const registry = createAnalyzeModuleRegistry();
    for (const manifest of OPTIONAL_ANALYZE_MANIFESTS) {
      registry.registerManifest(manifest);
    }

    const optionals = registry.listOptionalManifests();
    expect(optionals.map((m) => m.id)).toEqual([
      "analysis.transmission",
      "analysis.magnon-optics",
      "analysis.nonlinear-sto",
      "analysis.mfm",
    ]);
    expect(optionals.every((m) => m.core === false)).toBe(true);

    // Disabled optional modules stay hidden from active rail manifests until toggled
    expect(
      registry.listManifests().some((m) => m.id === "analysis.transmission"),
    ).toBe(false);

    // Toggle all 3 optional plugins on and verify lazy load returns real AnalyzeModulePlugin
    for (const manifest of optionals) {
      expect(registry.toggleOptionalModule(manifest.id, true)).toBe(true);
      expect(registry.isOptionalModuleEnabled(manifest.id)).toBe(true);
      const plugin = await registry.loadPlugin(manifest.id);
      expect(plugin.id).toBe(manifest.id);
      expect(plugin.label).toBe(manifest.label);
      expect(typeof plugin.LeftPanel).toBe("function");
      expect(typeof plugin.CenterWorkspace).toBe("function");
      expect(plugin.RightToolPanels.length).toBeGreaterThanOrEqual(2);
      expect(plugin.commands.length).toBeGreaterThanOrEqual(1);
    }

    expect(
      registry.listManifests().some((m) => m.id === "analysis.nonlinear-sto"),
    ).toBe(true);
  });

  it("keeps modules/analysis-time-domain as a clean deprecation wrapper forwarding postprocess metadata without circular imports", () => {
    expect(timeDomainLegacyPublic.id).toBe("analysis.time-domain");
    expect(timeDomainLegacyPublic.deprecated).toBe(true);
    expect(timeDomainLegacyPublic.supersededBy).toBe(POSTPROCESS_MODULE_ID);
    expect(DEPRECATED_TIME_DOMAIN_MODULE_ID).toBe("analysis.time-domain");
    expect(REPLACEMENT_POSTPROCESS_MODULE_ID).toBe("analysis.postprocess");
    expect(FORWARDED_METADATA).toBe(POSTPROCESS_MODULE_METADATA);
    expect(POSTPROCESS_OPERATIONS).toHaveLength(5);
  });

  it("pins source before await during runSinglePipeline and isolates errors/synthetic fallbacks from quantitative modules", async () => {
    const sourceA: StandaloneFileAnalysisSource = {
      kind: "standalone-file",
      id: "standalone-file:/data/run-A/traj.zarr",
      path: "/data/run-A/traj.zarr",
      format: "zarr_v3",
      label: "run-A",
    };
    const sourceB: StandaloneFileAnalysisSource = {
      kind: "standalone-file",
      id: "standalone-file:/data/run-B/traj.zarr",
      path: "/data/run-B/traj.zarr",
      format: "zarr_v3",
      label: "run-B",
    };

    let releaseRun!: () => void;
    const gate = new Promise<void>((resolve) => {
      releaseRun = resolve;
    });
    const transport: TrajectoryApiTransport = {
      async requestJson<TResponse, TBody = unknown>(
        _path: string,
        opts: { body?: TBody },
      ): Promise<TResponse> {
        const spec = opts.body as TrajectoryPipelineSpec;
        await gate;
        if (spec.path.includes("missing")) {
          throw new ControlRoomApiError("File not found", 404);
        }
        return {
          ...runLocalTrajectoryTransform(spec),
          synthetic_fallback: false,
        } as TResponse;
      },
    };

    const context = createAnalysisContextStore({ activeSource: sourceA });
    const registry = createDerivedDatasetRegistry();
    const controller = createPostprocessWorkspaceController({
      analysisContext: context,
      derivedRegistry: registry,
      clientOptions: { transport, sessionless: true },
    });
    controller.syncFromAnalysisContext();

    // Start FFT on source A, then switch activeSource to B before await completes
    const pending = controller.runSinglePipeline();
    context.setActiveSource(sourceB);
    releaseRun();
    const outcome = await pending;

    expect(outcome).not.toBeNull();
    // Derived dataset MUST belong to pinned source A, never newly active source B
    expect(outcome?.derivedDataset.parentSourceId).toBe(sourceA.id);
    expect(registry.listForSource(sourceA.id)).toHaveLength(1);
    expect(registry.listForSource(sourceB.id)).toHaveLength(0);
    // Source B's active derived dataset must NOT be polluted by source A's late response
    expect(context.get().activeSource?.id).toBe(sourceB.id);
    expect(context.get().activeDerivedDatasetId).toBeNull();

    // Missing file MUST error by default (no silent synthetic fallback)
    const missingOutcome = await controller.runSinglePipeline({
      specOverride: { path: "/data/missing.zarr" },
    });
    expect(missingOutcome).toBeNull();
    expect(controller.get().runSingleError).toContain("File not found");

    // Explicit fallbackToLocal synthetic result must NOT enter quantitative resonance/dispersion modules
    const synthController = createPostprocessWorkspaceController({
      analysisContext: createAnalysisContextStore({ activeSource: sourceB }),
      derivedRegistry: registry,
      clientOptions: { transport, sessionless: true, fallbackToLocal: true },
    });
    const synthOutcome = await synthController.runSinglePipeline({
      specOverride: { path: "/data/missing.zarr" },
    });
    expect(synthOutcome?.result.synthetic_fallback).toBe(true);
    expect(synthOutcome?.derivedDataset.isSynthetic).toBe(true);
    expect(synthOutcome?.derivedDataset.compatibleModules).toEqual([POSTPROCESS_MODULE_ID]);
  });

  it("replaces stale selection on workspace switch, drops late list/manual-refresh/pipeline/recipe responses from workspace A, and isolates derived dataset ownership", async () => {
    let releaseLateListA!: () => void;
    const lateListAGate = new Promise<void>((resolve) => {
      releaseLateListA = resolve;
    });
    let markListAEntered!: () => void;
    const listAEntered = new Promise<void>((resolve) => {
      markListAEntered = resolve;
    });
    let releaseLatePipelineA!: () => void;
    const latePipelineAGate = new Promise<void>((resolve) => {
      releaseLatePipelineA = resolve;
    });
    let markPipelineAEntered!: () => void;
    const pipelineAEntered = new Promise<void>((resolve) => {
      markPipelineAEntered = resolve;
    });
    let releaseLateRecipesA!: () => void;
    const lateRecipesAGate = new Promise<void>((resolve) => {
      releaseLateRecipesA = resolve;
    });
    let markRecipesAEntered!: () => void;
    const recipesAEntered = new Promise<void>((resolve) => {
      markRecipesAEntered = resolve;
    });

    let listACallCount = 0;
    let listAAborted = false;
    let pipelineAAborted = false;
    const savedPersistenceCalls: Array<{ base: string; url: string }> = [];

    const apiA = new ControlRoomApi({
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
      baseUrl: "https://workspace-a.example",
      expectedApiInstance: null,
      sessionId: "sess-a",
      fetchImpl: async (input, init) => {
        const url =
          typeof input === "string"
            ? input
            : input instanceof URL
              ? input.toString()
              : input.url;
        const method = (
          init?.method ?? (input instanceof Request ? input.method : "GET")
        ).toUpperCase();
        const signal =
          init?.signal ?? (input instanceof Request ? input.signal : undefined);

        if (url.includes("/trajectories/list")) {
          listACallCount += 1;
          if (listACallCount === 2) {
            if (signal?.aborted) {
              listAAborted = true;
            } else {
              signal?.addEventListener("abort", () => {
                listAAborted = true;
              });
            }
            markListAEntered();
            await lateListAGate;
          }
          return new Response(
            JSON.stringify({
              trajectories: [
                {
                  path: "/runs/a/A.zarr",
                  name: "A.zarr",
                  format: "zarr_v3",
                  size_bytes: 1024,
                  source: "session",
                },
              ],
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        if (url.includes("/trajectories/run")) {
          if (signal?.aborted) {
            pipelineAAborted = true;
          } else {
            signal?.addEventListener("abort", () => {
              pipelineAAborted = true;
            });
          }
          const body = (
            typeof init?.body === "string"
              ? JSON.parse(init.body)
              : input instanceof Request
                ? await input.clone().json()
                : { path: "/runs/a/A.zarr", component: "mz", operation: "temporal_fft" }
          ) as TrajectoryPipelineSpec;
          markPipelineAEntered();
          await latePipelineAGate;
          return new Response(
            JSON.stringify({
              ...runLocalTrajectoryTransform(body),
              cache_key: "shared_cache_key_001",
              synthetic_fallback: false,
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        if (url.includes("/analysis/persistence/sidecar")) {
          if (method === "PUT" || method === "POST") {
            savedPersistenceCalls.push({ base: "A", url });
            return new Response(JSON.stringify({ schema_version: "1.0", records: [] }), {
              status: 200,
              headers: { "content-type": "application/json" },
            });
          }
          markRecipesAEntered();
          await lateRecipesAGate;
          return new Response(
            JSON.stringify({
              schema_version: "1.0",
              records: [
                {
                  recordId: "recipe-from-a",
                  kind: "postprocess-recipe",
                  sourceId: "standalone-file:/runs/a/A.zarr",
                  moduleId: POSTPROCESS_MODULE_ID,
                  label: "Recipe A",
                  schemaVersion: "analysis.postprocess.single.v1",
                  payload: { kind: "single-trajectory" },
                  updatedAtIso: "2026-12-05T00:00:00.000Z",
                },
              ],
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        return new Response(JSON.stringify({}), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      },
    });

    const apiB = new ControlRoomApi({
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
      baseUrl: "https://workspace-b.example",
      expectedApiInstance: null,
      sessionId: "sess-b",
      fetchImpl: async (input, init) => {
        const url =
          typeof input === "string"
            ? input
            : input instanceof URL
              ? input.toString()
              : input.url;
        if (url.includes("/trajectories/list")) {
          return new Response(
            JSON.stringify({
              trajectories: [
                {
                  path: "/runs/b/B.zarr",
                  name: "B.zarr",
                  format: "zarr_v3",
                  size_bytes: 2048,
                  source: "session",
                },
              ],
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        const method = (
          init?.method ?? (input instanceof Request ? input.method : "GET")
        ).toUpperCase();
        if (
          url.includes("/analysis/persistence/sidecar") &&
          (method === "PUT" || method === "POST")
        ) {
          savedPersistenceCalls.push({ base: "B", url });
        }
        return new Response(JSON.stringify({ schema_version: "1.0", records: [] }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      },
    });

    const context = createAnalysisContextStore();
    const registry = createDerivedDatasetRegistry();
    const controller = createPostprocessWorkspaceController({
      analysisContext: context,
      derivedRegistry: registry,
      hasLiveSession: () => true,
    });

    // 1. Workspace A loads A.zarr and selects it.
    controller.setRuntimeApi(apiA);
    const listA = await controller.refreshTrajectoryList();
    expect(listA.map((t) => t.path)).toEqual(["/runs/a/A.zarr"]);
    expect(controller.get().selectedTrajectoryPath).toBe("/runs/a/A.zarr");
    expect(controller.get().spec.path).toBe("/runs/a/A.zarr");

    // 2. Start uncancelled manual refresh (no external AbortSignal, matching PostprocessLeftPanel:122),
    //    a single pipeline run (with persist_to_results=true), and a recipe load on Workspace A.
    const lateListPromise = controller.refreshTrajectoryList();
    const latePipelinePromise = controller.runSinglePipeline({
      specOverride: { path: "/runs/a/A.zarr", persist_to_results: true },
    });
    const sourceA: StandaloneFileAnalysisSource = {
      kind: "standalone-file",
      id: "standalone-file:/runs/a/A.zarr",
      path: "/runs/a/A.zarr",
      format: "zarr_v3",
      label: "A.zarr",
    };
    const lateRecipesPromise = controller.loadSavedRecipes(sourceA);

    // Wait until all 3 Workspace A requests are genuinely in flight on fetchImpl.
    await Promise.all([listAEntered, pipelineAEntered, recipesAEntered]);

    // 3. Switch to Workspace B BEFORE any of A's requests settle.
    controller.setRuntimeApi(apiB);
    expect(listAAborted).toBe(true);
    expect(pipelineAAborted).toBe(true);
    expect(controller.get().selectedTrajectoryPath).toBeNull();
    expect(controller.get().spec.path).toBe("");

    // Refresh B -> selects B.zarr cleanly (NOT A.zarr!).
    const listB = await controller.refreshTrajectoryList();
    expect(listB.map((t) => t.path)).toEqual(["/runs/b/B.zarr"]);
    expect(controller.get().selectedTrajectoryPath).toBe("/runs/b/B.zarr");
    expect(controller.get().spec.path).toBe("/runs/b/B.zarr");

    // 4. Release ALL late responses from Workspace A (even though fetchImpl resolved ignoring abort).
    releaseLateListA();
    releaseLatePipelineA();
    releaseLateRecipesA();
    const [lateListResult, latePipelineResult, lateRecipesResult] = await Promise.all([
      lateListPromise,
      latePipelinePromise,
      lateRecipesPromise,
    ]);

    expect(lateListResult).toEqual([]);
    expect(latePipelineResult).toBeNull();
    expect(lateRecipesResult).toEqual([]);

    // Workspace B state, DerivedDatasetRegistry, AnalysisContextStore, and persistence MUST remain untouched by A!
    expect(controller.get().availableTrajectories.map((t) => t.path)).toEqual(["/runs/b/B.zarr"]);
    expect(controller.get().selectedTrajectoryPath).toBe("/runs/b/B.zarr");
    expect(controller.get().spec.path).toBe("/runs/b/B.zarr");
    expect(controller.get().lastSingleResult).toBeNull();
    expect(controller.get().savedRecipes).toEqual([]);
    expect(registry.listAll()).toHaveLength(0);
    expect(context.get().activeDerivedDatasetId).toBeNull();
    expect(savedPersistenceCalls).toEqual([]);

    // 5. Even within the SAME workspace, refreshing to a list without the previously selected file
    // replaces both `selectedTrajectoryPath` and `spec.path` with the new list's first entry.
    let sameWorkspacePaths = ["/runs/same/old.zarr"];
    const sameWsController = createPostprocessWorkspaceController({
      analysisContext: createAnalysisContextStore(),
      derivedRegistry: createDerivedDatasetRegistry(),
      client: createTrajectoryPostprocessingClient({
        transport: {
          async requestJson<TResponse>(): Promise<TResponse> {
            return {
              trajectories: sameWorkspacePaths.map((p) => ({
                path: p,
                name: p.split("/").pop()!,
                format: "zarr_v3",
                size_bytes: 512,
                source: "session",
              })),
            } as TResponse;
          },
        },
        sessionless: true,
      }),
    });
    await sameWsController.refreshTrajectoryList();
    expect(sameWsController.get().selectedTrajectoryPath).toBe("/runs/same/old.zarr");
    expect(sameWsController.get().spec.path).toBe("/runs/same/old.zarr");

    sameWorkspacePaths = ["/runs/same/new.zarr"];
    await sameWsController.refreshTrajectoryList();
    expect(sameWsController.get().selectedTrajectoryPath).toBe("/runs/same/new.zarr");
    expect(sameWsController.get().spec.path).toBe("/runs/same/new.zarr");
  });

  it("aborts in-flight ops and resets workspace state on same-API session switches and clearRuntimeApiIf", async () => {
    let listSessAAborted = false;
    let pipelineSessAAborted = false;
    let releaseLateListA!: () => void;
    let releaseLatePipelineA!: () => void;
    let markListAEntered!: () => void;
    let markPipelineAEntered!: () => void;
    const lateListAGate = new Promise<void>((resolve) => {
      releaseLateListA = resolve;
    });
    const latePipelineAGate = new Promise<void>((resolve) => {
      releaseLatePipelineA = resolve;
    });
    const listAEntered = new Promise<void>((resolve) => {
      markListAEntered = resolve;
    });
    const pipelineAEntered = new Promise<void>((resolve) => {
      markPipelineAEntered = resolve;
    });
    let sessAListCount = 0;

    const sharedApi = new ControlRoomApi({
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
      baseUrl: "https://same-backend.example",
      expectedApiInstance: null,
      sessionId: "sess-a",
      fetchImpl: async (input, init) => {
        const url =
          typeof input === "string"
            ? input
            : input instanceof URL
              ? input.toString()
              : input.url;
        const signal = init?.signal ?? (input instanceof Request ? input.signal : undefined);

        if (url.includes("/sessions/sess-a/") && url.includes("/trajectories/list")) {
          sessAListCount += 1;
          if (sessAListCount === 1) {
            return new Response(
              JSON.stringify({
                trajectories: [
                  {
                    path: "/runs/sess-a/A.zarr",
                    name: "A.zarr",
                    format: "zarr_v3",
                    size_bytes: 512,
                    source: "session",
                  },
                ],
              }),
              { status: 200, headers: { "content-type": "application/json" } },
            );
          }
          signal?.addEventListener("abort", () => {
            listSessAAborted = true;
          });
          markListAEntered();
          await lateListAGate;
          return new Response(
            JSON.stringify({
              trajectories: [
                {
                  path: "/runs/sess-a/STALE.zarr",
                  name: "STALE.zarr",
                  format: "zarr_v3",
                  size_bytes: 512,
                  source: "session",
                },
              ],
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }

        if (url.includes("/sessions/sess-a/") && url.includes("/trajectories/run")) {
          signal?.addEventListener("abort", () => {
            pipelineSessAAborted = true;
          });
          markPipelineAEntered();
          await latePipelineAGate;
          return new Response(
            JSON.stringify({
              operation: "spectrum_fft",
              path: "/runs/sess-a/A.zarr",
              quantity: "m",
              selected_array: "m",
              summary: { peak_frequency_hz: 5.0e9 },
              series: [
                {
                  label: "stale-sess-a",
                  x_label: "f",
                  x_unit: "GHz",
                  y_label: "P",
                  y_unit: "a.u.",
                  x: [1, 2],
                  y: [0.1, 0.9],
                },
              ],
              synthetic_fallback: false,
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }

        if (url.includes("/sessions/sess-b/") && url.includes("/trajectories/list")) {
          return new Response(
            JSON.stringify({
              trajectories: [
                {
                  path: "/runs/sess-b/B.zarr",
                  name: "B.zarr",
                  format: "zarr_v3",
                  size_bytes: 1024,
                  source: "session",
                },
              ],
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }

        return new Response(JSON.stringify({ schema_version: "1.0", records: [] }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      },
    });

    const context = createAnalysisContextStore();
    const registry = createDerivedDatasetRegistry();
    const controller = createPostprocessWorkspaceController({
      analysisContext: context,
      derivedRegistry: registry,
      hasLiveSession: () => true,
    });

    controller.setRuntimeApi(sharedApi);
    const listA = await controller.refreshTrajectoryList();
    expect(listA.map((t) => t.path)).toEqual(["/runs/sess-a/A.zarr"]);
    expect(controller.get().selectedTrajectoryPath).toBe("/runs/sess-a/A.zarr");

    // Start in-flight list + pipeline under sess-a.
    const lateListPromise = controller.refreshTrajectoryList();
    const latePipelinePromise = controller.runSinglePipeline({
      specOverride: { path: "/runs/sess-a/A.zarr" },
    });
    await Promise.all([listAEntered, pipelineAEntered]);

    // Switch active session on the SAME ControlRoomApi instance (sess-a -> sess-b).
    sharedApi.setActiveSessionId("sess-b");

    expect(listSessAAborted).toBe(true);
    expect(pipelineSessAAborted).toBe(true);
    expect(controller.get().availableTrajectories).toEqual([]);
    expect(controller.get().selectedTrajectoryPath).toBeNull();
    expect(controller.get().spec.path).toBe("");
    expect(controller.get().lastSingleResult).toBeNull();

    // Refresh under sess-b selects B.zarr.
    const listB = await controller.refreshTrajectoryList();
    expect(listB.map((t) => t.path)).toEqual(["/runs/sess-b/B.zarr"]);
    expect(controller.get().selectedTrajectoryPath).toBe("/runs/sess-b/B.zarr");

    // Release late sess-a responses -> MUST be dropped without clobbering sess-b.
    releaseLateListA();
    releaseLatePipelineA();
    expect(await lateListPromise).toEqual([]);
    expect(await latePipelinePromise).toBeNull();
    expect(controller.get().availableTrajectories.map((t) => t.path)).toEqual([
      "/runs/sess-b/B.zarr",
    ]);
    expect(controller.get().selectedTrajectoryPath).toBe("/runs/sess-b/B.zarr");
    expect(controller.get().lastSingleResult).toBeNull();
    expect(registry.listAll()).toHaveLength(0);

    // Unmounting / clearing runtime API MUST also reset workspace state cleanly.
    controller.clearRuntimeApiIf(sharedApi);
    expect(controller.get().availableTrajectories).toEqual([]);
    expect(controller.get().selectedTrajectoryPath).toBeNull();
    expect(controller.get().spec.path).toBe("");
  });

  it("rejects late list, pipeline, and recipe saves across same-ID reopen (A@1 -> A@2) and current alias scope changes", async () => {
    const scopeA1 = "session=A&epoch=ep-1&request_scope_epoch=inst-1%3A1";
    const scopeA2 = "session=A&epoch=ep-2&request_scope_epoch=inst-1%3A2";

    let listA1Aborted = false;
    let pipelineA1Aborted = false;
    let releaseListA1!: () => void;
    let releasePipelineA1!: () => void;
    let markListA1Entered!: () => void;
    let markPipelineA1Entered!: () => void;
    const listA1Gate = new Promise<void>((r) => {
      releaseListA1 = r;
    });
    const pipelineA1Gate = new Promise<void>((r) => {
      releasePipelineA1 = r;
    });
    const listA1Entered = new Promise<void>((r) => {
      markListA1Entered = r;
    });
    const pipelineA1Entered = new Promise<void>((r) => {
      markPipelineA1Entered = r;
    });
    const recipeSaveScopes: Array<string | null> = [];

    const api = new ControlRoomApi({
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
      baseUrl: "https://reopen-postprocess.example",
      expectedApiInstance: null,
      sessionId: "A",
      fetchImpl: async (input, init) => {
        const url =
          typeof input === "string"
            ? input
            : input instanceof URL
              ? input.toString()
              : input.url;
        const headers = new Headers(
          init?.headers ?? (input instanceof Request ? input.headers : undefined),
        );
        const scope = headers.get("x-fullmag-session-scope");
        const signal = init?.signal ?? (input instanceof Request ? input.signal : undefined);
        const method = (
          init?.method ?? (input instanceof Request ? input.method : "GET")
        ).toUpperCase();

        if (url.includes("/trajectories/list")) {
          if (scope === scopeA1) {
            signal?.addEventListener("abort", () => {
              listA1Aborted = true;
            });
            markListA1Entered();
            await listA1Gate;
            return new Response(
              JSON.stringify({
                trajectories: [
                  {
                    path: "/runs/a1/old-A.zarr",
                    name: "old-A.zarr",
                    format: "zarr_v3",
                    size_bytes: 512,
                    source: "session",
                  },
                ],
              }),
              { status: 200, headers: { "content-type": "application/json" } },
            );
          }
          return new Response(
            JSON.stringify({
              trajectories: [
                {
                  path: "/runs/a2/new-A.zarr",
                  name: "new-A.zarr",
                  format: "zarr_v3",
                  size_bytes: 1024,
                  source: "session",
                },
              ],
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }

        if (url.includes("/trajectories/run")) {
          signal?.addEventListener("abort", () => {
            pipelineA1Aborted = true;
          });
          markPipelineA1Entered();
          await pipelineA1Gate;
          return new Response(
            JSON.stringify({
              operation: "spectrum_fft",
              path: "/runs/a1/old-A.zarr",
              quantity: "m",
              selected_array: "m",
              summary: { peak_frequency_hz: 4.2e9 },
              series: [],
              synthetic_fallback: false,
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }

        if (url.includes("/analysis/persistence/sidecar") && (method === "PUT" || method === "POST")) {
          recipeSaveScopes.push(scope);
          return new Response(JSON.stringify({ schema_version: "1.0", records: [] }), {
            status: 200,
            headers: { "content-type": "application/json" },
          });
        }

        return new Response(JSON.stringify({ schema_version: "1.0", records: [] }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      },
    });
    api.setSessionScopeKey(scopeA1);

    const context = createAnalysisContextStore();
    const registry = createDerivedDatasetRegistry();
    const controller = createPostprocessWorkspaceController({
      analysisContext: context,
      derivedRegistry: registry,
      hasLiveSession: () => true,
    });
    controller.setRuntimeApi(api);

    // 1. Start list + pipeline (with persist_to_results) under A@1.
    const lateListPromise = controller.refreshTrajectoryList();
    const latePipelinePromise = controller.runSinglePipeline({
      specOverride: { path: "/runs/a1/old-A.zarr", persist_to_results: true },
    });
    await Promise.all([listA1Entered, pipelineA1Entered]);

    // 2. Reopen SAME session ID "A" with new epoch A@2 (activeSessionId stays "A").
    api.setSessionScopeKey(scopeA2);
    expect(listA1Aborted).toBe(true);
    expect(pipelineA1Aborted).toBe(true);

    // Refresh under A@2 loads new-A.zarr.
    const listA2 = await controller.refreshTrajectoryList();
    expect(listA2.map((t) => t.path)).toEqual(["/runs/a2/new-A.zarr"]);
    expect(controller.get().selectedTrajectoryPath).toBe("/runs/a2/new-A.zarr");

    // 3. Release late A@1 list and pipeline -> MUST be rejected with ZERO derived dataset or recipe saves!
    releaseListA1();
    releasePipelineA1();
    expect(await lateListPromise).toEqual([]);
    expect(await latePipelinePromise).toBeNull();
    expect(controller.get().availableTrajectories.map((t) => t.path)).toEqual([
      "/runs/a2/new-A.zarr",
    ]);
    expect(controller.get().lastSingleResult).toBeNull();
    expect(registry.listAll()).toHaveLength(0);
    expect(recipeSaveScopes).toEqual([]);

    // 4. Local `current` alias (activeSessionId === null) changing underlying scope via getDiagnosticSessionScope
    //    WITHOUT even changing activeSessionId ALSO rejects late old-A.zarr responses!
    let dynamicScope = scopeA1;
    let releaseCurrentList!: () => void;
    let markCurrentListEntered!: () => void;
    const currentListGate = new Promise<void>((r) => {
      releaseCurrentList = r;
    });
    const currentListEntered = new Promise<void>((r) => {
      markCurrentListEntered = r;
    });
    const currentApi = new ControlRoomApi({
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
      baseUrl: "http://127.0.0.1:8765",
      expectedApiInstance: null,
      sessionId: null,
      getDiagnosticSessionScope: () => dynamicScope,
      fetchImpl: async () => {
        markCurrentListEntered();
        await currentListGate;
        return new Response(
          JSON.stringify({
            trajectories: [
              {
                path: "/runs/current/old-A.zarr",
                name: "old-A.zarr",
                format: "zarr_v3",
                size_bytes: 256,
                source: "session",
              },
            ],
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      },
    });
    const currentController = createPostprocessWorkspaceController({
      analysisContext: createAnalysisContextStore(),
      derivedRegistry: createDerivedDatasetRegistry(),
      hasLiveSession: () => true,
    });
    currentController.setRuntimeApi(currentApi);

    const lateCurrentPromise = currentController.refreshTrajectoryList();
    await currentListEntered;
    dynamicScope = "session=B&epoch=ep-b1&request_scope_epoch=inst-1%3A9";
    releaseCurrentList();
    expect(await lateCurrentPromise).toEqual([]);
    expect(currentController.get().availableTrajectories).toEqual([]);
  });

  it("drops stale A@1 scope and aborts in-flight postprocess list when /v2/sessions advances to A@2 while status is still stale", async () => {
    const scopeA1 = sessionRequestScopeKey({
      sessionId: "session-a",
      sessionEpoch: "ep-a1",
      requestScopeEpoch: "inst-1:1",
    })!;
    const scopeA2 = sessionRequestScopeKey({
      sessionId: "session-a",
      sessionEpoch: "ep-a2",
      requestScopeEpoch: "inst-1:2",
    })!;

    const runScenario = async (sessionId: string | null) => {
      const runtimeStore = new ResourceRuntimeStore();
      const staleStatus = {
        session: {
          session_id: "session-a",
          session_epoch: "ep-a1",
          request_scope_epoch: "inst-1:1",
        },
      } as unknown as LiveStatusResource;
      const listA1 = {
        sessions: [
          {
            current: true,
            session_id: "session-a",
            status: "ready",
            session_epoch: 1,
            session_scope: scopeA1,
          },
        ],
      } as unknown as SessionListResource;
      const listA2 = {
        sessions: [
          {
            current: true,
            session_id: "session-a",
            status: "ready",
            session_epoch: 2,
            session_scope: scopeA2,
          },
        ],
      } as unknown as SessionListResource;

      runtimeStore.updateData(SESSIONS_PATH, listA1, "rev-a1");
      runtimeStore.updateData(SESSION_STATUS_RESOURCE_KEY, staleStatus, 1);

      let listAborted = false;
      let releaseList!: () => void;
      let markListEntered!: () => void;
      const listGate = new Promise<void>((r) => {
        releaseList = r;
      });
      const listEntered = new Promise<void>((r) => {
        markListEntered = r;
      });

      const api = new ControlRoomApi({
        allowLocalAuthoringPin: false,
        allowLocalBridgeCapability: false,
        baseUrl: "http://127.0.0.1:8765",
        expectedApiInstance: null,
        sessionId,
        fetchImpl: async (_input, init) => {
          init?.signal?.addEventListener("abort", () => {
            listAborted = true;
          });
          markListEntered();
          await listGate;
          return new Response(
            JSON.stringify({
              trajectories: [
                {
                  path: "/runs/a1/old-A.zarr",
                  name: "old-A.zarr",
                  format: "zarr_v3",
                  size_bytes: 256,
                  source: "session",
                },
              ],
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        },
      });

      const scopeSource = createCommandSessionScopeSource(
        runtimeStore,
        null,
        () => api.getActiveSessionId(),
        (listener) => api.subscribeActiveSessionId(listener),
      );
      api.setSessionScopeKey(scopeSource.getScopeKey());
      expect(api.getSessionScopeKey()).toBe(scopeA1);
      const unsub = scopeSource.subscribe(() => {
        api.setSessionScopeKey(scopeSource.getScopeKey());
      });

      const controller = createPostprocessWorkspaceController({
        analysisContext: createAnalysisContextStore(),
        derivedRegistry: createDerivedDatasetRegistry(),
        hasLiveSession: () => true,
      });
      controller.setRuntimeApi(api);

      try {
        const inFlight = controller.refreshTrajectoryList();
        await listEntered;

        // /v2/sessions updates to A@2 while SESSION_STATUS_RESOURCE_KEY still holds stale A@1!
        runtimeStore.updateData(SESSIONS_PATH, listA2, "rev-a2");
        expect(scopeSource.getScopeKey()).toBeNull();
        expect(api.getSessionScopeKey()).toBeNull();
        expect(listAborted).toBe(true);

        releaseList();
        expect(await inFlight).toEqual([]);
        expect(controller.get().availableTrajectories).toEqual([]);
      } finally {
        unsub();
      }
    };

    await runScenario("session-a");
    await runScenario(null);
  });

  it("skips registry.register for delayed A@1 folder-batch after switch to A@2 without evicting A@2 cache, while preserving manual Cancel partial results on active A@1", async () => {
    const scopeA1 = sessionRequestScopeKey({
      sessionId: "session-a",
      sessionEpoch: "ep-a1",
      requestScopeEpoch: "inst-1:1",
    })!;
    const scopeA2 = sessionRequestScopeKey({
      sessionId: "session-a",
      sessionEpoch: "ep-a2",
      requestScopeEpoch: "inst-1:2",
    })!;

    let releaseA1Batch!: () => void;
    let markA1BatchEntered!: () => void;
    const a1BatchGate = new Promise<void>((r) => {
      releaseA1Batch = r;
    });
    const a1BatchEntered = new Promise<void>((r) => {
      markA1BatchEntered = r;
    });

    const api = new ControlRoomApi({
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
      baseUrl: "http://127.0.0.1:8765",
      expectedApiInstance: null,
      sessionId: "session-a",
      fetchImpl: async (input, init) => {
        const body = (
          input instanceof Request
            ? await input.clone().json().catch(() => ({}))
            : init?.body
              ? await new Response(init.body).json().catch(() => ({}))
              : {}
        ) as { path?: string };
        const reqPath = body.path ?? "/runs/batch/m0.zarr";
        if (reqPath.includes("/a1/")) {
          markA1BatchEntered();
          await a1BatchGate;
          // Simulate a response that still resolves after session switched (e.g. already buffered before abort).
          return new Response(
            JSON.stringify({
              cache_key: "a1-member-key",
              cached: false,
              operation: "temporal_fft",
              frequencies_hz: Array.from({ length: 128 }, (_, i) => i * 1e9),
              psd: Array.from({ length: 128 }, () => 1.0),
              chi_real: [],
              chi_imag: [],
              peaks: [{ frequency_hz: 5e9, amplitude: 1.0, fwhm_hz: 0.2e9 }],
              k_axis_rad_per_m: [],
              k2_axis_rad_per_m: [],
              stft_times_s: [],
              python_script: "",
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        return new Response(
          JSON.stringify({
            cache_key: `a2-member-${reqPath}`,
            cached: false,
            operation: "temporal_fft",
            frequencies_hz: Array.from({ length: 128 }, (_, i) => i * 1e9),
            psd: Array.from({ length: 128 }, () => 2.0),
            chi_real: [],
            chi_imag: [],
            peaks: [{ frequency_hz: 14e9, amplitude: 2.0, fwhm_hz: 0.2e9 }],
            k_axis_rad_per_m: [],
            k2_axis_rad_per_m: [],
            stft_times_s: [],
            python_script: "",
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      },
    });
    api.setSessionScopeKey(scopeA1);

    // Tight payload cache budget: only ONE folder-batch sweep payload fits at a time.
    const registry = createDerivedDatasetRegistry({ maxPayloadBytes: 2_600 });
    const context = createAnalysisContextStore();
    const controller = createPostprocessWorkspaceController({
      analysisContext: context,
      derivedRegistry: registry,
      hasLiveSession: () => true,
    });
    controller.setRuntimeApi(api);

    const sourceA1: FolderBatchAnalysisSource = {
      kind: "folder-batch",
      id: "folder-batch:/a1",
      rootPath: "/a1",
      label: "Batch A@1",
      memberPaths: ["/a1/H_010mT.zarr"],
      sweepParameter: { name: "H", unit: "mT", values: [10] },
      discoveryRevision: 1,
    };
    const sourceA2: FolderBatchAnalysisSource = {
      kind: "folder-batch",
      id: "folder-batch:/a2",
      rootPath: "/a2",
      label: "Batch A@2",
      memberPaths: ["/a2/H_020mT.zarr"],
      sweepParameter: { name: "H", unit: "mT", values: [20] },
      discoveryRevision: 1,
    };

    // 1. Start A@1 folder batch (deferred).
    const delayedA1Promise = controller.runBatchRecipe({
      source: sourceA1,
      aggregationMode: "sweep-map",
      concurrency: 1,
      specOverride: { operation: "temporal_fft", persist_to_results: false },
    });
    await a1BatchEntered;

    // 2. Switch live session to A@2 and run A@2's folder batch, filling the tight cache budget.
    api.setSessionScopeKey(scopeA2);
    const a2Outcome = await controller.runBatchRecipe({
      source: sourceA2,
      aggregationMode: "sweep-map",
      concurrency: 1,
      specOverride: { operation: "temporal_fft", persist_to_results: false },
    });
    expect(a2Outcome).not.toBeNull();
    const a2DatasetId = a2Outcome!.derivedDataset.id;
    const a2LeaseId = a2Outcome!.derivedDataset.payloadLeaseId;
    expect(registry.getPayload(a2LeaseId)).toBeDefined();

    // 3. Release delayed A@1 batch -> MUST NOT register into registry and MUST NOT evict A@2's payload!
    releaseA1Batch();
    expect(await delayedA1Promise).toBeNull();
    expect(registry.listAll().map((d) => d.id)).toEqual([a2DatasetId]);
    expect(registry.getPayload(a2LeaseId)).toBeDefined();

    // 4. Manual Cancel while STILL on active A@2 preserves partial completed member for active A@2.
    let releaseSecondMember!: () => void;
    let markSecondMemberEntered!: () => void;
    const secondMemberGate = new Promise<void>((r) => {
      releaseSecondMember = r;
    });
    const secondMemberEntered = new Promise<void>((r) => {
      markSecondMemberEntered = r;
    });
    const cancelApi = new ControlRoomApi({
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
      baseUrl: "http://127.0.0.1:8765",
      expectedApiInstance: null,
      sessionId: "session-a",
      fetchImpl: async (input, init) => {
        const body = (
          input instanceof Request
            ? await input.clone().json().catch(() => ({}))
            : init?.body
              ? await new Response(init.body).json().catch(() => ({}))
              : {}
        ) as { path?: string };
        const reqPath = body.path ?? "";
        if (reqPath.includes("H_020mT")) {
          markSecondMemberEntered();
          await secondMemberGate;
          throw new DOMException("Aborted", "AbortError");
        }
        return new Response(
          JSON.stringify({
            cache_key: "partial-member-1",
            cached: false,
            operation: "temporal_fft",
            frequencies_hz: [5e9, 10e9],
            psd: [0.2, 1.0],
            chi_real: [],
            chi_imag: [],
            peaks: [],
            k_axis_rad_per_m: [],
            k2_axis_rad_per_m: [],
            stft_times_s: [],
            python_script: "",
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      },
    });
    cancelApi.setSessionScopeKey(scopeA2);
    const cancelRegistry = createDerivedDatasetRegistry();
    const cancelController = createPostprocessWorkspaceController({
      analysisContext: createAnalysisContextStore(),
      derivedRegistry: cancelRegistry,
      hasLiveSession: () => true,
    });
    cancelController.setRuntimeApi(cancelApi);
    const partialSource: FolderBatchAnalysisSource = {
      kind: "folder-batch",
      id: "folder-batch:/partial",
      rootPath: "/partial",
      label: "Partial Active Batch",
      memberPaths: ["/partial/H_010mT.zarr", "/partial/H_020mT.zarr"],
      sweepParameter: { name: "H", unit: "mT", values: [10, 20] },
      discoveryRevision: 1,
    };
    const partialPromise = cancelController.runBatchRecipe({
      source: partialSource,
      aggregationMode: "sweep-map",
      concurrency: 1,
      specOverride: { operation: "temporal_fft", persist_to_results: false },
    });
    await secondMemberEntered;
    cancelController.cancelBatchRecipe();
    releaseSecondMember();
    const partialOutcome = await partialPromise;
    expect(partialOutcome).not.toBeNull();
    expect(partialOutcome!.cancelled).toBe(true);
    expect(partialOutcome!.completedRows).toHaveLength(1);
    expect(cancelRegistry.get(partialOutcome!.derivedDataset.id)).not.toBeNull();
  });

  it("supports quick speed presets (Full / Draft 50x50 / Stride ::2), device-info telemetry, and arbitrary frequency mode extraction", async () => {
    const requestedSpecs: TrajectoryPipelineSpec[] = [];
    const transport: TrajectoryApiTransport = {
      async requestJson<TResponse, TBody = unknown>(
        path: string,
        opts: { body?: TBody },
      ): Promise<TResponse> {
        if (path.endsWith("/device-info")) {
          return {
            native_linked: true,
            has_cuda: true,
            has_cufft: true,
            has_cublas: true,
            has_cudss: false,
            has_mkl_dfti: false,
            has_openmp: true,
            cpu_threads: 40,
            cuda_device_count: 1,
            total_vram_bytes: 16 * 1024 ** 3,
            free_vram_bytes: 14 * 1024 ** 3,
            device_name: "NVIDIA RTX 4080 SUPER",
          } as TResponse;
        }
        if (path.endsWith("/inspect")) {
          const req = opts.body as TrajectoryInspectRequest;
          return {
            ...buildFakeInspectResponse(req.path),
            grid_shape: [200, 200, 1],
            total_frames: 512,
            axis_order: "soa_t_c_cell",
          } as TResponse;
        }
        if (path.endsWith("/run")) {
          const spec = opts.body as TrajectoryPipelineSpec;
          requestedSpecs.push(spec);
          const f0 = spec.focus_frequency_hz ?? 10.5e9;
          return {
            ...runLocalTrajectoryTransform(spec),
            synthetic_fallback: false,
            effective_grid_shape: spec.downsample_shape
              ? [spec.downsample_shape[2], spec.downsample_shape[1], spec.downsample_shape[0]]
              : [200, 200, 1],
            effective_nt: 512,
            compute_telemetry: {
              requested_device: "auto",
              executed_mode: "gpu_full",
              backend_label: "cuda_cufft_full",
              estimated_vram_bytes: 32 * 1024 * 1024,
              free_vram_bytes: 14 * 1024 ** 3,
              usable_vram_bytes: 10 * 1024 ** 3,
              tile_count: 1,
              elapsed_ms: 4.2,
            },
            mode_slice_2d: {
              nx: 4,
              ny: 4,
              focus_frequency_hz: f0,
              amplitude: Array(16).fill(1),
              phase: Array(16).fill(0),
              cell_size_m: [20e-9, 20e-9, 5e-9],
              component: "mx",
            },
          } as TResponse;
        }
        throw new Error(`Unexpected path: ${path}`);
      },
    };

    const context = createAnalysisContextStore();
    const registry = createDerivedDatasetRegistry();
    const controller = createPostprocessWorkspaceController({
      analysisContext: context,
      derivedRegistry: registry,
      clientOptions: { transport, sessionless: true },
    });

    const dev = await controller.refreshDeviceInfo();
    expect(dev?.has_cuda).toBe(true);
    expect(controller.get().deviceInfo?.device_name).toBe("NVIDIA RTX 4080 SUPER");

    await controller.inspectTrajectoryPath("/data/sinc_10ghz/fields/m.zarr");

    // Draft 50x50 preset uses canonical [tz, ty, tx] = [1, 50, 50]
    controller.applyQuickSpeedPreset("draft_50");
    expect(controller.get().spec.downsample_shape).toEqual([1, 50, 50]);
    expect(controller.get().spec.strides).toBeNull();

    controller.applyQuickSpeedPreset("stride_2");
    expect(controller.get().spec.downsample_shape).toBeNull();
    expect(controller.get().spec.strides).toEqual([1, 1, 2, 2]);

    controller.applyQuickSpeedPreset("full");
    expect(controller.get().spec.downsample_shape).toBeNull();
    expect(controller.get().spec.strides).toBeNull();

    // Arbitrary f0 mode extraction opens 2D mode pane and updates focus frequency
    const extractedRef = await controller.extractModeAtFrequency(11.25e9);
    expect(extractedRef).not.toBeNull();
    expect(requestedSpecs.at(-1)?.focus_frequency_hz).toBe(11.25e9);
    expect(context.get().focus?.frequencyHz).toBe(11.25e9);
    expect(context.get().splitMode).toBe("split-2d");
  });
});
