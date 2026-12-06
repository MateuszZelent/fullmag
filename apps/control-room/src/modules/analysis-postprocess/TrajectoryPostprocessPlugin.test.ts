import { describe, expect, it } from "vitest";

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
import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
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
