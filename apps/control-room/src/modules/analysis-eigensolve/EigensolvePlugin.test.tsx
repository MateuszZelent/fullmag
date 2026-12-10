import { act, StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

vi.mock("echarts", () => ({
  init: vi.fn(() => ({
    dispose: vi.fn(),
    off: vi.fn(),
    on: vi.fn(),
    resize: vi.fn(),
    setOption: vi.fn(),
  })),
}));

import { KernelContext } from "@/kernel/KernelContext";
import {
  analysisContextStore,
  analysisRunCatalogStore,
  buildActiveStudySourceId,
  buildDerivedDatasetOwnerKey,
  createAnalysisContextStore,
  createDerivedDatasetRegistry,
} from "@/kernel/analysis";
import type { AnalysisRunCatalogItem } from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import {
  findElement,
  installSimulationPreparationTestDom,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";
import type { KernelApi } from "@/kernel/types";
import { DEFAULT_PERMALLOY_PARAMS } from "@/shared/domain/analysis/magnonicsPhysics";
import type { ComplexModeVector } from "@/shared/domain/analysis/modeDiagnostics";
import { EigenmodeSpectrumCard } from "./components/EigenmodeSpectrumCard";
import { ModeThumbnailStrip } from "./components/ModeThumbnailStrip";
import { OverlapMatrixCard } from "./components/OverlapMatrixCard";
import {
  EigensolveSyncController,
  eigensolveAnalysisPlugin,
} from "./eigensolveAnalysisPlugin";
import { INITIAL_NATIVE_EIGEN_MODES_STATE } from "./eigensolveStore";
import {
  buildModeVectorCacheKey,
  createBoundedModeLruLoader,
  estimateModeVectorBytes,
  type BulkModeLoadProgress,
  type BulkModeLoadRequest,
} from "./bulkModeLoader";
import {
  buildBulkLoadRequestsFromModes,
  buildEigenModeVectorCacheScope,
  buildModeFieldRef,
  buildModeThumbnailPixels,
  formatEigenNumber,
  generateEigensolvePythonSnippet,
  loadNativeEigenModesForSource,
  openOverlapComparisonPair,
  parseNativeEigenModesPayload,
  resolveEigensolveBundle,
  resolveEigenSpectrumContext,
  resolveSignedStiffnessState,
  selectEigenModeIntoContext,
  sortEigenModes,
  type EigenModeEntry,
} from "./eigensolveModel";
import {
  createEigensolveModuleStore,
  eigensolveModuleStore,
} from "./eigensolveStore";

function makeCircularVector(nPts: number, phaseOffset = 0, spatialFreq = 1): ComplexModeVector {
  const reX = new Float64Array(nPts);
  const imX = new Float64Array(nPts);
  const reY = new Float64Array(nPts);
  const imY = new Float64Array(nPts);
  const reZ = new Float64Array(nPts);
  const imZ = new Float64Array(nPts);

  for (let i = 0; i < nPts; i++) {
    const theta = (2 * Math.PI * spatialFreq * i) / Math.max(1, nPts) + phaseOffset;
    const amp = Math.cos(theta);
    reX[i] = amp;
    imX[i] = 0;
    reY[i] = 0;
    imY[i] = amp; // circular precession: m_y = i * m_x
    reZ[i] = 0;
    imZ[i] = 0;
  }
  return { reX, imX, reY, imY, reZ, imZ };
}

function makeSampleModes(): EigenModeEntry[] {
  return [
    {
      id: "m-2",
      modeIndex: 2,
      label: "Edge Mode",
      frequencyGHz: 8.4,
      eta: 0.25,
      veffRatio: 0.18,
      ipr: 5.56,
      ellipticityFactor: 1.45,
      alphaEff: 0.0116,
      linewidthFwhmGHz: 0.195,
      qualityFactor: 43,
      lifetimeNs: 1.63,
      decayLengthUm: null,
      serverStiffness: null,
      runId: "run-fem-1",
      quantityId: "eigenmode_2",
      discretization: "fem",
      hasSpatialVector: true,
    },
    {
      id: "m-0",
      modeIndex: 0,
      label: "Quasi-Uniform",
      frequencyGHz: 11.2,
      eta: 0.98,
      veffRatio: 0.84,
      ipr: 1.19,
      ellipticityFactor: 1.05,
      alphaEff: 0.0084,
      linewidthFwhmGHz: 0.188,
      qualityFactor: 59.5,
      lifetimeNs: 1.69,
      decayLengthUm: 2.1,
      serverStiffness: {
        exchange: 2.4,
        dipolar: -1.6, // mode-softening negative term!
        zeeman: 6.2,
        anisotropy: 0.4,
      },
      runId: "run-fem-1",
      quantityId: "eigenmode_0",
      discretization: "fem",
      hasSpatialVector: true,
    },
    {
      id: "m-1",
      modeIndex: 1,
      label: "Azimuthal m=1",
      frequencyGHz: 14.1,
      eta: 0.52,
      veffRatio: 0.51,
      ipr: 1.96,
      ellipticityFactor: 1.22,
      alphaEff: 0.0098,
      linewidthFwhmGHz: 0.276,
      qualityFactor: 51.1,
      lifetimeNs: 1.15,
      decayLengthUm: 1.8,
      serverStiffness: null,
      runId: "run-fem-1",
      quantityId: "eigenmode_1",
      discretization: "fem",
      hasSpatialVector: true,
    },
  ];
}

describe("analysis-eigensolve plugin (Decision 2B Stiffness & Call E Bounded LRU Loader)", () => {
  it("sorts Mode Thumbnail Strip by f | eta_nu | V_eff/V | alpha_eff and loads clicked mode into context", () => {
    const modes = makeSampleModes();

    expect(sortEigenModes(modes, "frequency").map((m) => m.id)).toEqual(["m-2", "m-0", "m-1"]);
    expect(sortEigenModes(modes, "eta").map((m) => m.id)).toEqual(["m-0", "m-1", "m-2"]);
    expect(sortEigenModes(modes, "veff").map((m) => m.id)).toEqual(["m-2", "m-1", "m-0"]);
    expect(sortEigenModes(modes, "alpha_eff").map((m) => m.id)).toEqual(["m-0", "m-1", "m-2"]);

    const store = createAnalysisContextStore();
    const ref = selectEigenModeIntoContext(modes[1]!, store);
    expect(ref.sourceKind).toBe("eigen-mode");
    expect(ref.modeId).toBe("m-0");
    expect(store.get().activeResultFieldRef?.id).toBe("eigen-mode:m-0");
    expect(store.get().focus?.modeId).toBe("m-0");
  });

  it("Decision 2B & frontend.md §9: preserves signed solver stiffness, renders unsupported when absent, and badges opt-in client estimate APPROXIMATE (Client)", () => {
    const modes = makeSampleModes();
    const solverMode = modes[1]!; // has serverStiffness with negative dipolar softening
    const missingServerMode = modes[0]!; // serverStiffness: null
    const vec = makeCircularVector(64);

    // 1. Exact solver stiffness preserves negative softening term (zero 0..100% bars)
    const solverState = resolveSignedStiffnessState(solverMode, vec, {
      allowClientEstimate: false,
      material: DEFAULT_PERMALLOY_PARAMS,
    });
    expect(solverState.status).toBe("solver");
    expect(solverState.badge).toBe("SOLVER");
    const dipolar = solverState.terms.find((t) => t.kind === "dipolar")!;
    expect(dipolar.valueGHz).toBe(-1.6);
    expect(dipolar.role).toBe("softening");

    // 2. Absent server stiffness with default opt-in OFF strictly returns `unsupported` (never fabricates!)
    const unsupportedState = resolveSignedStiffnessState(missingServerMode, vec, {
      allowClientEstimate: false,
      material: DEFAULT_PERMALLOY_PARAMS,
    });
    expect(unsupportedState.status).toBe("unsupported");
    expect(unsupportedState.badge).toBe("UNSUPPORTED");
    expect(unsupportedState.terms).toHaveLength(0);

    // 3. Explicit user opt-in with loaded vector returns strictly dimensionless shape diagnostics (ZERO fabricated GHz/mT bars!)
    const approxState = resolveSignedStiffnessState(missingServerMode, vec, {
      allowClientEstimate: true,
      material: DEFAULT_PERMALLOY_PARAMS,
    });
    expect(approxState.status).toBe("shape_diagnostics");
    expect(approxState.badge).toBe("SHAPE DIAGNOSTICS (Client)");
    expect(approxState.terms).toHaveLength(0);
    expect(approxState.shapeDiagnostics).not.toBeNull();
    expect(approxState.shapeDiagnostics!.inPlaneFraction).toBeCloseTo(1.0, 5);
    expect(approxState.shapeDiagnostics!.outOfPlaneFraction).toBeCloseTo(0.0, 5);

    // 4. Opt-in WITHOUT a loaded vector stays safely `unsupported`
    const noVecState = resolveSignedStiffnessState(missingServerMode, undefined, {
      allowClientEstimate: true,
      material: DEFAULT_PERMALLOY_PARAMS,
    });
    expect(noVecState.status).toBe("unsupported");
    expect(noVecState.terms).toHaveLength(0);
  });

  it("Call E: enforces bounded LRU maxModes & maxBytes caps with streaming progress, cache reuse, and AbortSignal cancel", async () => {
    const vecSize = 64;
    const singleBytes = estimateModeVectorBytes(makeCircularVector(vecSize));
    let fetchCalls = 0;

    const loader = createBoundedModeLruLoader({
      maxModes: 3,
      maxBytes: singleBytes * 2 + 64, // allows at most 2 modes in memory at once
      fetcher: async (_req) => {
        fetchCalls += 1;
        return makeCircularVector(vecSize, fetchCalls * 0.2, fetchCalls);
      },
    });

    const requests: BulkModeLoadRequest[] = [
      { modeId: "m-0" },
      { modeId: "m-1" },
      { modeId: "m-2" },
      { modeId: "m-3" },
      { modeId: "m-4" },
    ];

    const progressLog: BulkModeLoadProgress[] = [];
    const result = await loader.loadModes(requests, {
      onProgress: (p) => progressLog.push(p),
    });

    // Only 3 modes within maxModes cap; 2 skipped by maxModes, plus 3rd skipped by maxBytes cap!
    expect(result.loadedIds).toEqual(["m-0", "m-1"]);
    expect(result.skippedByCapIds).toContain("m-3");
    expect(result.skippedByCapIds).toContain("m-4");
    expect(result.skippedByCapIds).toContain("m-2");
    expect(result.stats.usedBytes).toBeLessThanOrEqual(singleBytes * 2 + 64);
    expect(progressLog.length).toBeGreaterThan(2);
    expect(progressLog[progressLog.length - 1]!.running).toBe(false);

    // Second run on cached modes hits LRU cache with zero additional fetches
    const prevCalls = fetchCalls;
    const secondRun = await loader.loadModes([{ modeId: "m-0" }, { modeId: "m-1" }]);
    expect(fetchCalls).toBe(prevCalls);
    expect(secondRun.loadedIds).toEqual(["m-0", "m-1"]);

    // AbortSignal cancels streaming cleanly
    const abortController = new AbortController();
    abortController.abort();
    const cancelledRun = await loader.loadModes([{ modeId: "m-9" }], {
      signal: abortController.signal,
    });
    expect(cancelledRun.cancelled).toBe(true);
    expect(cancelledRun.loadedIds).toHaveLength(0);
  });

  it("computes Hermitian overlap matrix, Verba-Korber diagnostics, thumbnails, and opens Mode A vs B on cell click", async () => {
    const registry = createDerivedDatasetRegistry();
    const store = createAnalysisContextStore();
    const modes = makeSampleModes();

    const loader = createBoundedModeLruLoader({
      maxModes: 8,
      maxBytes: 10 * 1024 * 1024,
      fetcher: async (req) => {
        if (req.modeId === "m-0") return makeCircularVector(64, 0, 1);
        if (req.modeId === "m-1") return makeCircularVector(64, 0, 2);
        // Partially hybridized with m-0 (cos + 0.5*cos(2x))
        const v0 = makeCircularVector(64, 0, 1);
        const v1 = makeCircularVector(64, 0, 2);
        const reX = new Float64Array(64);
        const imY = new Float64Array(64);
        for (let i = 0; i < 64; i++) {
          reX[i] = v0.reX[i]! + 0.6 * v1.reX[i]!;
          imY[i] = v0.imY[i]! + 0.6 * v1.imY[i]!;
        }
        return {
          reX,
          imX: new Float64Array(64),
          reY: new Float64Array(64),
          imY,
          reZ: new Float64Array(64),
          imZ: new Float64Array(64),
        };
      },
    });

    await loader.loadModes(buildBulkLoadRequestsFromModes(modes));

    const bundle = resolveEigensolveBundle({
      activeSource: null,
      activeDerivedDatasetId: null,
      registry,
      loader,
      sortBy: "frequency",
      selectedModeId: "m-0",
      allowClientStiffnessEstimate: false,
      material: DEFAULT_PERMALLOY_PARAMS,
      explicitModes: modes,
    });

    expect(bundle.loadedVectorCount).toBe(3);
    expect(bundle.overlapMatrix).not.toBeNull();
    expect(bundle.overlapMatrix!.size).toBe(3);
    // Diagonal is 1.0, m-0 and m-1 are orthogonal (~0), hybridized m-2 overlaps both
    expect(bundle.overlapMatrix!.matrix[0]![0]).toBeCloseTo(1.0, 5);
    expect(bundle.overlapMatrix!.hybridizations[0]!.overlap).toBeGreaterThan(0.4);

    // Published solver ellipticity (1.05) is PRESERVED instead of overwritten with client defaults,
    // while modes with missing (NaN) metrics are enriched from their loaded spatial vector!
    const enrichedM0 = bundle.sortedModes.find((m) => m.id === "m-0")!;
    expect(enrichedM0.ellipticityFactor).toBeCloseTo(1.05, 5);
    expect(enrichedM0.thumbnailGrid).not.toBeNull();
    const px = buildModeThumbnailPixels(enrichedM0.thumbnailGrid!);
    expect(px.rgba.length).toBe(px.width * px.height * 4);

    // Mode with missing solver ellipticity gets enriched cleanly to ~1.0 from circular vector
    const bundleMissingMetrics = resolveEigensolveBundle({
      activeSource: null,
      activeDerivedDatasetId: null,
      registry,
      loader,
      sortBy: "frequency",
      selectedModeId: "m-0",
      allowClientStiffnessEstimate: false,
      material: DEFAULT_PERMALLOY_PARAMS,
      explicitModes: [
        { ...modes[1]!, ellipticityFactor: Number.NaN, veffRatio: Number.NaN, ipr: Number.NaN },
      ],
    });
    expect(bundleMissingMetrics.sortedModes[0]!.ellipticityFactor).toBeCloseTo(1.0, 2);

    // Clicking overlap cell (modeA, modeB) opens Mode A vs B in AnalysisContextStore
    const pair = openOverlapComparisonPair(modes[0]!, modes[1]!, store);
    expect(store.get().activeResultFieldRef?.id).toBe(pair.primary.id);
    expect(store.get().secondaryResultFieldRef?.id).toBe(pair.secondary.id);
    expect(store.get().splitMode).toBe("compare-ab");

    // Store & Python export sanity
    const modStore = createEigensolveModuleStore();
    expect(modStore.get().allowClientStiffnessEstimate).toBe(false);
    expect(formatEigenNumber(-1.6, 2, "GHz")).toBe("\u22121.60\u2009GHz");
    const py = generateEigensolvePythonSnippet(enrichedM0, 32, 256 * 1024 * 1024);
    expect(py).toContain("def hermitian_overlap");
  });

  it("loads saved-run native eigen_spectrum manifest with an empty derivedDatasetRegistry and maps frequency_imag_hz -> GHz", async () => {
    const emptyRegistry = createDerivedDatasetRegistry();
    const loader = createBoundedModeLruLoader();
    const savedRun = {
      kind: "saved-run" as const,
      id: "saved-run:eig-99",
      runId: "eig-99",
      folderPath: "/runs/eig-99",
      label: "Persisted Eigen Run",
      discretization: "fem" as const,
    };

    const loaded = await loadNativeEigenModesForSource(savedRun, {
      fetchDatasets: async () =>
        ({
          schema_version: "1",
          run_id: "eig-99",
          items: [
            {
              dataset_id: "modal-eigen-stage-0",
              product_kind: "modal_eigen",
              title: "Eigenmode Spectrum",
            },
          ],
        }) as unknown as Awaited<ReturnType<NonNullable<Parameters<typeof loadNativeEigenModesForSource>[1]>["fetchDatasets"] extends (...a: never[]) => infer R ? () => R : never>>,
      fetchDatasetItems: async () =>
        ({
          schema_version: "1",
          run_id: "eig-99",
          dataset_id: "modal-eigen-stage-0",
          dataset_revision: "rev-1",
          limit: 200,
          total_count: 2,
          items: [
            {
              item_id: "sample-0000/mode-0000",
              item_kind: "eigen_mode",
              sample_id: "sample-0000",
              display_index: 0,
              frequency_hz: 10.5e9,
              frequency_imag_hz: 0.105e9,
              field_ref: {
                field_id: "mode_field_0",
                field_revision: "rev-1",
                resource_key: "m",
                status: "ready",
                quantity_id: "eigenmode_0",
                mesh_ref: { mesh_id: "fem-mesh-1" },
              },
            },
            {
              item_id: "sample-0000/mode-0001",
              item_kind: "eigen_mode",
              sample_id: "sample-0000",
              display_index: 1,
              frequency_hz: 14.2e9,
              frequency_imag_hz: 0.0, // lossless eigenmode!
            },
          ],
        }) as unknown as Awaited<ReturnType<NonNullable<Parameters<typeof loadNativeEigenModesForSource>[1]>["fetchDatasetItems"] extends (...a: never[]) => infer R ? () => R : never>>,
    });

    expect(loaded.datasetId).toBe("modal-eigen-stage-0");
    expect(loaded.modes).toHaveLength(2);
    expect(loaded.modes[0]!.frequencyGHz).toBeCloseTo(10.5, 5);
    expect(loaded.modes[0]!.imaginaryFrequencyGHz).toBeCloseTo(0.105, 6);
    expect(loaded.modes[0]!.alphaEff).toBeCloseTo(0.01, 5);
    expect(loaded.modes[0]!.meshId).toBe("fem-mesh-1");
    expect(loaded.modes[1]!.imaginaryFrequencyGHz).toBe(0);
    expect(loaded.modes[1]!.alphaEff).toBe(0);
    expect(loaded.modes[1]!.lifetimeNs).toBe(Number.POSITIVE_INFINITY);

    // Feeds directly into resolveEigensolveBundle even with empty derivedDatasetRegistry
    const bundle = resolveEigensolveBundle({
      activeSource: savedRun,
      activeDerivedDatasetId: null,
      registry: emptyRegistry,
      loader,
      sortBy: "frequency",
      selectedModeId: null,
      allowClientStiffnessEstimate: false,
      material: DEFAULT_PERMALLOY_PARAMS,
      explicitModes: loaded.modes,
    });
    expect(bundle.hasRealModes).toBe(true);
    expect(bundle.sortedModes).toHaveLength(2);

    // Direct modal_manifest.rs `samples[].modes[]` parser also maps frequency_real_hz & frequency_imag_hz
    const manifestModes = parseNativeEigenModesPayload({
      samples: [
        {
          modes: [
            {
              mode_id: "sample-0000/mode-0000",
              raw_mode_index: 0,
              frequency_real_hz: 9.8e9,
              frequency_imag_hz: 0.098e9,
              mode_field_available: true,
              mode_field_id: "sample_0_mode_0",
              dominant_polarization: "in_plane",
            },
          ],
        },
      ],
    });
    expect(manifestModes).toHaveLength(1);
    expect(manifestModes[0]!.frequencyGHz).toBeCloseTo(9.8, 5);
    expect(manifestModes[0]!.imaginaryFrequencyGHz).toBeCloseTo(0.098, 6);
    expect(manifestModes[0]!.alphaEff).toBeCloseTo(0.01, 5);

    // Run-scoped eigenmode field_ref routes on its field id while preserving an explicit
    // canonical snapshot whenever the published field reference supplies one.
    const eigenItemModes = parseNativeEigenModesPayload(
      {
        items: [
          {
            item_id: "sample-0000/mode-0000",
            item_kind: "eigen_mode",
            label: "Mode 1",
            frequency_hz: 1.0173e9,
            field_ref: {
              field_id: "analysis:eigen:sample-0000:mode-0000",
              quantity_id: "m",
              status: "ready",
            },
          },
          {
            item_id: "sample-0000/mode-0002",
            item_kind: "eigen_mode",
            label: "Mode 3",
            frequency_hz: 1.0915e9,
            field_ref: null,
          },
        ],
      },
      { runId: "current", discretization: "fem" },
    );
    expect(eigenItemModes).toHaveLength(2);
    expect(eigenItemModes[0]!.quantityId).toBe("analysis:eigen:sample-0000:mode-0000");
    expect(eigenItemModes[0]!.snapshotId).toBeUndefined();
    expect(eigenItemModes[0]!.hasSpatialVector).toBe(true);
    expect(eigenItemModes[1]!.quantityId).toBeUndefined();
    expect(eigenItemModes[1]!.snapshotId).toBeUndefined();
    expect(eigenItemModes[1]!.hasSpatialVector).toBe(false);
  });

  it("routes EigensolveCenterWorkspace native eigenmode fetches through workspace kernel.api instead of the default local backend", async () => {
    const dom = installSimulationPreparationTestDom();
    const originalCreateElement = dom.document.createElement.bind(dom.document);
    dom.document.createElement = ((tagName: string) => {
      const el = originalCreateElement(tagName);
      if (tagName.toLowerCase() === "canvas") {
        (el as unknown as { getContext?: () => null }).getContext = () => null;
      }
      return el;
    }) as typeof dom.document.createElement;
    const globalFetchSpy = vi.fn(() => {
      throw new Error("Default local backend fetch must NOT be called in remote Eigensolve workspace");
    });
    vi.stubGlobal("fetch", globalFetchSpy);

    const observed: Array<{ url: string; auth: string | null }> = [];
    const remoteApi = new ControlRoomApi({
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
      authToken: "remote-eigen-token",
      baseUrl: "https://proxy.example/team/backend",
      expectedApiInstance: null,
      sessionId: "B",
      fetchImpl: async (input, init) => {
        const url =
          typeof input === "string"
            ? input
            : input instanceof URL
              ? input.toString()
              : input.url;
        observed.push({
          url,
          auth: new Headers(init?.headers).get("authorization"),
        });
        if (url.endsWith("/datasets")) {
          return new Response(
            JSON.stringify({
              schema_version: "1",
              run_id: "eig-remote",
              items: [
                {
                  dataset_id: "modal-eigen-stage-0",
                  product_kind: "modal_eigen",
                  title: "Remote Eigenmode Spectrum",
                },
              ],
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        return new Response(
          JSON.stringify({
            schema_version: "1",
            run_id: "eig-remote",
            dataset_id: "modal-eigen-stage-0",
            dataset_revision: "rev-1",
            limit: 200,
            total_count: 1,
            items: [
              {
                item_id: "sample-0000/mode-0000",
                item_kind: "eigen_mode",
                sample_id: "sample-0000",
                display_index: 0,
                frequency_hz: 11.2e9,
                frequency_imag_hz: 0.056e9,
              },
            ],
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      },
    });

    analysisContextStore.setActiveSource({
      kind: "active-study",
      id: "active-study:B:eig-remote",
      sessionId: "B",
      runId: "eig-remote",
      status: "ready",
      label: "Remote Eigen Study",
      discretization: "fem",
    });

    const CenterWorkspace = eigensolveAnalysisPlugin.CenterWorkspace;
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={{ api: remoteApi } as unknown as KernelApi}>
            <EigensolveSyncController />
            <CenterWorkspace
              moduleId="analysis.eigensolve"
              splitMode="split-2d"
              viewSurface="analyze-2d"
            />
          </KernelContext.Provider>,
        );
      });
      for (let i = 0; i < 20; i++) {
        if (observed.length >= 4) break;
        await act(async () => {
          await new Promise((resolve) => setTimeout(resolve, 10));
        });
      }

      expect(globalFetchSpy).not.toHaveBeenCalled();
      const observedUrls = observed.map((entry) => entry.url);
      expect(observedUrls).toContain(
        "https://proxy.example/team/backend/v2/analysis/runs/eig-remote/datasets",
      );
      expect(observedUrls).toContain(
        "https://proxy.example/team/backend/v2/analysis/runs/eig-remote/frequency-domain/eigen/diagnostics/solver.v1",
      );
      expect(observedUrls).toContain(
        "https://proxy.example/team/backend/v2/analysis/runs/eig-remote/frequency-domain/eigen/spectrum.v2",
      );
      expect(observedUrls).toContain(
        "https://proxy.example/team/backend/v2/analysis/runs/eig-remote/datasets/modal-eigen-stage-0/items?limit=200",
      );
      expect(
        observed.every(
          (entry) =>
            entry.url.startsWith("https://proxy.example/team/backend/") &&
            entry.auth === "Bearer remote-eigen-token",
        ),
      ).toBe(true);
    } finally {
      await act(async () => {
        root.unmount();
      });
      analysisContextStore.reset();
      vi.unstubAllGlobals();
      dom.restore();
    }
  });

  it("isolates shared LRU mode vectors across backends, sessions, and runs with identical native mode IDs while keeping intra-run cache hits", async () => {
    const makeConstantVector = (
      nPts: number,
      xPattern: (i: number) => number,
      yPattern: (i: number) => number,
    ): ComplexModeVector => {
      const reX = new Float64Array(nPts);
      const imX = new Float64Array(nPts);
      const reY = new Float64Array(nPts);
      const imY = new Float64Array(nPts);
      const reZ = new Float64Array(nPts);
      const imZ = new Float64Array(nPts);
      for (let i = 0; i < nPts; i++) {
        reX[i] = xPattern(i);
        reY[i] = yPattern(i);
      }
      return { reX, imX, reY, imY, reZ, imZ };
    };

    const run1Modes: EigenModeEntry[] = [
      {
        ...makeSampleModes()[1]!,
        id: "sample-0000/mode-0000",
        modeIndex: 0,
        label: "Run 1 Mode 0",
        runId: "run-shared-1",
        quantityId: "eigenmode_0",
        ellipticityFactor: Number.NaN,
      },
      {
        ...makeSampleModes()[2]!,
        id: "sample-0000/mode-0001",
        modeIndex: 1,
        label: "Run 1 Mode 1",
        runId: "run-shared-1",
        quantityId: "eigenmode_1",
        ellipticityFactor: Number.NaN,
      },
    ];
    const run2Modes: EigenModeEntry[] = [
      {
        ...run1Modes[0]!,
        label: "Run 2 Mode 0",
        runId: "run-shared-2",
      },
      {
        ...run1Modes[1]!,
        label: "Run 2 Mode 1",
        runId: "run-shared-2",
      },
    ];

    const apiA = new ControlRoomApi({
      baseUrl: "https://backend-a.example/api",
      sessionId: "sess-a",
      expectedApiInstance: null,
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
    });
    const apiB = new ControlRoomApi({
      baseUrl: "https://backend-b.example/api",
      sessionId: "sess-b",
      expectedApiInstance: null,
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
    });

    const sourceA = {
      kind: "saved-run" as const,
      id: "saved-run:run-shared-1",
      runId: "run-shared-1",
      folderPath: "/runs/run-shared-1",
      label: "Run 1",
      discretization: "fem" as const,
    };
    const sourceB = {
      kind: "saved-run" as const,
      id: "saved-run:run-shared-2",
      runId: "run-shared-2",
      folderPath: "/runs/run-shared-2",
      label: "Run 2",
      discretization: "fem" as const,
    };

    const fetchedKeys: string[] = [];
    const sharedLoader = createBoundedModeLruLoader({
      maxModes: 16,
      maxBytes: 10 * 1024 * 1024,
      fetcher: async (req) => {
        fetchedKeys.push(`${req.apiBaseUrl ?? ""}|${req.runId ?? ""}|${req.modeId}`);
        if (req.runId === "run-shared-1") {
          // Run 1: both modes point along +x with component 1 -> |<m0|m1>| == 1.0
          return makeConstantVector(16, () => 1, () => 0);
        }
        // Run 2: mode 0 points along +x with component 2, mode 1 points along +y with component 2 -> orthogonal (0.0)
        return req.modeId === "sample-0000/mode-0000"
          ? makeConstantVector(16, () => 2, () => 0)
          : makeConstantVector(16, () => 0, () => 2);
      },
    });

    const emptyRegistry = createDerivedDatasetRegistry();

    const preBundleA = resolveEigensolveBundle({
      activeSource: sourceA,
      activeDerivedDatasetId: null,
      registry: emptyRegistry,
      loader: sharedLoader,
      sortBy: "frequency",
      selectedModeId: "sample-0000/mode-0000",
      allowClientStiffnessEstimate: false,
      material: DEFAULT_PERMALLOY_PARAMS,
      explicitModes: run1Modes,
      api: apiA,
    });
    const reqsA = buildBulkLoadRequestsFromModes(preBundleA.sortedModes, preBundleA.cacheScope);
    const firstLoadA = await sharedLoader.loadModes(reqsA, {
      clientOptions: { api: apiA, sessionless: true },
      cacheScope: preBundleA.cacheScope,
    });
    expect(firstLoadA.vectors.get("sample-0000/mode-0000")?.reX[0]).toBe(1);
    expect(fetchedKeys).toHaveLength(2);

    // Cache hit MUST be preserved within the same run/scope (zero extra fetches).
    const repeatLoadA = await sharedLoader.loadModes(reqsA, {
      clientOptions: { api: apiA, sessionless: true },
      cacheScope: preBundleA.cacheScope,
    });
    expect(repeatLoadA.vectors.get("sample-0000/mode-0000")?.reX[0]).toBe(1);
    expect(fetchedKeys).toHaveLength(2);

    // Loading Run 2 on backend B with the EXACT SAME native modeIds MUST fetch distinct vectors.
    const preBundleB = resolveEigensolveBundle({
      activeSource: sourceB,
      activeDerivedDatasetId: null,
      registry: emptyRegistry,
      loader: sharedLoader,
      sortBy: "frequency",
      selectedModeId: "sample-0000/mode-0000",
      allowClientStiffnessEstimate: false,
      material: DEFAULT_PERMALLOY_PARAMS,
      explicitModes: run2Modes,
      api: apiB,
    });
    // Before loading Run 2, Run 2 MUST NOT see Run 1's cached vectors!
    expect(preBundleB.loadedVectorCount).toBe(0);

    const reqsB = buildBulkLoadRequestsFromModes(preBundleB.sortedModes, preBundleB.cacheScope);
    const firstLoadB = await sharedLoader.loadModes(reqsB, {
      clientOptions: { api: apiB, sessionless: true },
      cacheScope: preBundleB.cacheScope,
    });
    expect(fetchedKeys).toHaveLength(4);
    expect(firstLoadB.vectors.get("sample-0000/mode-0000")?.reX[0]).toBe(2);
    expect(firstLoadB.vectors.get("sample-0000/mode-0001")?.reY[0]).toBe(2);

    // Both bundles read their own distinct vectors and compute distinct overlap matrices.
    const bundleA = resolveEigensolveBundle({
      activeSource: sourceA,
      activeDerivedDatasetId: null,
      registry: emptyRegistry,
      loader: sharedLoader,
      sortBy: "frequency",
      selectedModeId: "sample-0000/mode-0000",
      allowClientStiffnessEstimate: false,
      material: DEFAULT_PERMALLOY_PARAMS,
      explicitModes: run1Modes,
      api: apiA,
    });
    const bundleB = resolveEigensolveBundle({
      activeSource: sourceB,
      activeDerivedDatasetId: null,
      registry: emptyRegistry,
      loader: sharedLoader,
      sortBy: "frequency",
      selectedModeId: "sample-0000/mode-0000",
      allowClientStiffnessEstimate: false,
      material: DEFAULT_PERMALLOY_PARAMS,
      explicitModes: run2Modes,
      api: apiB,
    });

    expect(bundleA.loadedVectorCount).toBe(2);
    expect(bundleB.loadedVectorCount).toBe(2);
    expect(bundleA.overlapMatrix?.matrix[0]?.[1]).toBeCloseTo(1.0, 5);
    expect(bundleB.overlapMatrix?.matrix[0]?.[1]).toBeCloseTo(0.0, 5);
  });

  it("includes saved-run projectId and ControlRoomApi activeSessionId in buildEigenModeVectorCacheScope", () => {
    const sharedApi = new ControlRoomApi({
      baseUrl: "https://same-backend.example/api",
      sessionId: "sess-1",
      expectedApiInstance: null,
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
    });

    // Two saved-run sources with identical runId across different projects MUST produce distinct cache scopes.
    const scopeProjA = buildEigenModeVectorCacheScope({
      activeSource: {
        kind: "saved-run",
        id: "saved-run:run-shared",
        runId: "run-shared",
        projectId: "proj-alpha",
        label: "Project Alpha Run",
      },
      api: sharedApi,
    });
    const scopeProjB = buildEigenModeVectorCacheScope({
      activeSource: {
        kind: "saved-run",
        id: "saved-run:run-shared",
        runId: "run-shared",
        projectId: "proj-beta",
        label: "Project Beta Run",
      },
      api: sharedApi,
    });
    expect(scopeProjA.projectId).toBe("proj-alpha");
    expect(scopeProjB.projectId).toBe("proj-beta");
    expect(scopeProjA.sessionId).toBe("sess-1");

    // Switching active session on the same ControlRoomApi MUST change cacheScope.sessionId
    // even for an active-study source whose literal sessionId was "current".
    const scopeSess1 = buildEigenModeVectorCacheScope({
      activeSource: {
        kind: "active-study",
        id: "active-study:current",
        sessionId: "current",
        runId: "current",
        status: "completed",
        label: "Current Study",
      },
      api: sharedApi,
    });
    expect(scopeSess1.sessionId).toBe("sess-1");

    sharedApi.setActiveSessionId("sess-2");
    const scopeSess2 = buildEigenModeVectorCacheScope({
      activeSource: {
        kind: "active-study",
        id: "active-study:current",
        sessionId: "current",
        runId: "current",
        status: "completed",
        label: "Current Study",
      },
      api: sharedApi,
    });
    expect(scopeSess2.sessionId).toBe("sess-2");
    expect(scopeSess2.sessionId).not.toBe(scopeSess1.sessionId);
  });

  it("isolates LRU mode vectors across same-ID session reopen (A@1 -> A@2) and current alias scope changes", async () => {
    const scopeA1 = "session=A&epoch=ep-1&request_scope_epoch=inst-1%3A1";
    const scopeA2 = "session=A&epoch=ep-2&request_scope_epoch=inst-1%3A2";

    const sharedApi = new ControlRoomApi({
      baseUrl: "https://backend-reopen.example/api",
      sessionId: "A",
      expectedApiInstance: null,
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
    });
    sharedApi.setSessionScopeKey(scopeA1);

    const identicalSource = {
      kind: "saved-run" as const,
      id: "saved-run:run-same",
      runId: "run-same",
      folderPath: "/runs/same",
      projectId: "proj-same",
      label: "Same Run",
      discretization: "fem" as const,
    };
    const identicalMode: EigenModeEntry = {
      id: "sample-0000/mode-0000",
      modeIndex: 0,
      label: "Mode 0",
      frequencyGHz: 6.5,
      dampingAlphaEff: 0.01,
      etaNu: 0.5,
      veffRatio: 0.4,
      ellipticity: 0.2,
      runId: "run-same",
      folderPath: "/runs/same",
      stageId: "stage-0",
      quantityId: "m",
      snapshotId: "snap-0",
      hasSpatialVector: true,
    };

    const makeVector = (firstValue: number): ComplexModeVector => {
      const reX = new Float64Array(8).fill(firstValue);
      const zeros = new Float64Array(8);
      return { reX, imX: zeros, reY: zeros, imY: zeros, reZ: zeros, imZ: zeros };
    };

    let fetchCount = 0;
    let activeGenerationValue = 1;
    const loader = createBoundedModeLruLoader({
      maxModes: 16,
      maxBytes: 10 * 1024 * 1024,
      fetcher: async () => {
        fetchCount += 1;
        return makeVector(activeGenerationValue);
      },
    });
    const emptyRegistry = createDerivedDatasetRegistry();

    // 1. Load under A@1 -> returns vector [1, ...]
    const preA1 = resolveEigensolveBundle({
      activeSource: identicalSource,
      activeDerivedDatasetId: null,
      registry: emptyRegistry,
      loader,
      sortBy: "frequency",
      selectedModeId: identicalMode.id,
      allowClientStiffnessEstimate: false,
      material: DEFAULT_PERMALLOY_PARAMS,
      explicitModes: [identicalMode],
      api: sharedApi,
    });
    const reqsA1 = buildBulkLoadRequestsFromModes(preA1.sortedModes, preA1.cacheScope);
    const loadA1 = await loader.loadModes(reqsA1, {
      clientOptions: { api: sharedApi, sessionScopeKey: scopeA1, sessionless: true },
      cacheScope: preA1.cacheScope,
    });
    expect(loadA1.vectors.get(identicalMode.id)?.reX[0]).toBe(1);
    expect(fetchCount).toBe(1);

    // 2. Reopen SAME session ID A at generation A@2 (same source, run, folder, project, stage, quantity, snapshot, modeId).
    activeGenerationValue = 2;
    sharedApi.setSessionScopeKey(scopeA2);

    const preA2 = resolveEigensolveBundle({
      activeSource: identicalSource,
      activeDerivedDatasetId: null,
      registry: emptyRegistry,
      loader,
      sortBy: "frequency",
      selectedModeId: identicalMode.id,
      allowClientStiffnessEstimate: false,
      material: DEFAULT_PERMALLOY_PARAMS,
      explicitModes: [identicalMode],
      api: sharedApi,
    });
    expect(preA2.loadedVectorCount).toBe(0);

    // Even passing the previous reqsA1 or newly built reqsA2 with clientOptions.sessionScopeKey=scopeA2 MUST NOT hit A@1!
    const reqsA2 = buildBulkLoadRequestsFromModes(preA2.sortedModes, preA2.cacheScope);
    const loadA2 = await loader.loadModes(reqsA2, {
      clientOptions: { api: sharedApi, sessionScopeKey: scopeA2, sessionless: true },
      cacheScope: preA2.cacheScope,
    });
    expect(loadA2.vectors.get(identicalMode.id)?.reX[0]).toBe(2);
    expect(fetchCount).toBe(2);

    // Also verify direct loadModes with only clientOptions.sessionScopeKey on `current` alias separates generations.
    const currentAliasApi = new ControlRoomApi({
      baseUrl: "https://backend-reopen.example/api",
      sessionId: null,
      expectedApiInstance: null,
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
    });
    activeGenerationValue = 3;
    const scopeB1 = "session=B&epoch=ep-b1&request_scope_epoch=inst-1%3A3";
    currentAliasApi.setSessionScopeKey(scopeB1);
    const loadCurrentB1 = await loader.loadModes(
      [{ modeId: identicalMode.id, runId: "run-same" }],
      { clientOptions: { api: currentAliasApi, sessionScopeKey: scopeB1 } },
    );
    expect(loadCurrentB1.vectors.get(identicalMode.id)?.reX[0]).toBe(3);

    activeGenerationValue = 4;
    const scopeB2 = "session=B&epoch=ep-b2&request_scope_epoch=inst-1%3A4";
    currentAliasApi.setSessionScopeKey(scopeB2);
    const loadCurrentB2 = await loader.loadModes(
      [{ modeId: identicalMode.id, runId: "run-same" }],
      { clientOptions: { api: currentAliasApi, sessionScopeKey: scopeB2 } },
    );
    expect(loadCurrentB2.vectors.get(identicalMode.id)?.reX[0]).toBe(4);
    expect(fetchCount).toBe(4);
  });

  it("ignores stale comparePairIds/selectedModeId on initial mount of a new workspace and drops in-flight vectors after clear()", async () => {
    // Part A: Evict Cached Mode Vectors (`loader.clear()`) invalidates any in-flight vector fetch via evictionGeneration.
    let releaseFetch!: () => void;
    let markFetchStarted!: () => void;
    const fetchGate = new Promise<void>((resolve) => {
      releaseFetch = resolve;
    });
    const fetchStarted = new Promise<void>((resolve) => {
      markFetchStarted = resolve;
    });
    const lru = createBoundedModeLruLoader({
      maxModes: 8,
      maxBytes: 1024 * 1024,
      fetcher: async () => {
        markFetchStarted();
        await fetchGate;
        return makeCircularVector(16);
      },
    });
    const loadPromise = lru.loadModes([{ modeId: "mode-inflight", runId: "run-1" }]);
    await fetchStarted;
    lru.clear();
    releaseFetch();
    const loadResult = await loadPromise;
    expect(loadResult.cancelled).toBe(true);
    expect(lru.stats().entryCount).toBe(0);
    expect(lru.getVector("mode-inflight")).toBeUndefined();

    // Part B: OverlapCompareToolPanel mounted under Workspace B MUST NOT show Workspace A's comparePairIds on initial render.
    const dom = installSimulationPreparationTestDom();
    eigensolveModuleStore.reset();
    const apiA = new ControlRoomApi({
      baseUrl: "https://workspace-a.example/api",
      sessionId: "sess-a",
      expectedApiInstance: null,
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
    });
    const apiB = new ControlRoomApi({
      baseUrl: "https://workspace-b.example/api",
      sessionId: "sess-b",
      expectedApiInstance: null,
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
    });
    const contextA = createAnalysisContextStore();
    const contextB = createAnalysisContextStore();
    const sourceA = {
      kind: "active-study" as const,
      id: "active-study:A",
      sessionId: "sess-a",
      runId: "run-1",
      status: "completed" as const,
      label: "Study A",
    };
    const sourceB = {
      kind: "active-study" as const,
      id: "active-study:B",
      sessionId: "sess-b",
      runId: "run-1",
      status: "completed" as const,
      label: "Study B",
    };
    contextA.setActiveSource(sourceA);
    contextB.setActiveSource(sourceB);

    const OverlapPanel = eigensolveAnalysisPlugin.RightToolPanels.find(
      (p) => p.id === "overlap-ab",
    )!.Component;

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      // Simulate Workspace A selecting compare pair ["mode-a0", "mode-a1"].
      const kernelA = {
        api: apiA,
        analysisContext: contextA,
        derivedDatasets: createDerivedDatasetRegistry(),
      } as unknown as KernelApi;
      const ownerAKey = buildModeVectorCacheKey(sourceA.id, {
        apiBaseUrl: apiA.getBaseUrl(),
        sessionId: apiA.getActiveSessionId(),
        sessionScopeKey: apiA.getSessionScopeKey(),
      });
      eigensolveModuleStore.setComparePairForOwner(ownerAKey, ["mode-a0", "mode-a1"]);

      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernelA}>
            <OverlapPanel moduleId="analysis.eigensolve" />
          </KernelContext.Provider>,
        );
      });
      expect(container.textContent).toContain("mode-a0");
      expect(container.textContent).toContain("mode-a1");

      // Unmount Workspace A and mount OverlapPanel fresh under Workspace B.
      await act(async () => root.unmount());
      const containerB = dom.document.createElement("div");
      const rootB = createRoot(containerB as unknown as Element);
      const kernelB = {
        api: apiB,
        analysisContext: contextB,
        derivedDatasets: createDerivedDatasetRegistry(),
      } as unknown as KernelApi;
      try {
        await act(async () => {
          rootB.render(
            <KernelContext.Provider value={kernelB}>
              <OverlapPanel moduleId="analysis.eigensolve" />
            </KernelContext.Provider>,
          );
        });
        expect(containerB.textContent).not.toContain("mode-a0");
        expect(containerB.textContent).not.toContain("mode-a1");
      } finally {
        await act(async () => rootB.unmount());
      }
    } finally {
      eigensolveModuleStore.reset();
      dom.restore();
    }
  });

  it("isolates active-study source IDs and eigen_spectrum derived datasets across same-session epoch transitions", () => {
    const scopeA1 = "session=sess-a&epoch=ep-a1&request_scope_epoch=inst-1%3A1";
    const scopeA2 = "session=sess-a&epoch=ep-a2&request_scope_epoch=inst-1%3A2";
    const api = new ControlRoomApi({
      baseUrl: "https://eigen-scope.example/api",
      sessionId: "sess-a",
      expectedApiInstance: null,
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
    });
    api.setSessionScopeKey(scopeA1);

    const sourceIdA1 = buildActiveStudySourceId({
      apiBaseUrl: api.getBaseUrl(),
      sessionId: "sess-a",
      runId: "run-1",
      sessionScopeKey: scopeA1,
    });
    const sourceIdA2 = buildActiveStudySourceId({
      apiBaseUrl: api.getBaseUrl(),
      sessionId: "sess-a",
      runId: "run-1",
      sessionScopeKey: scopeA2,
    });
    expect(sourceIdA1).not.toBe(sourceIdA2);

    const registry = createDerivedDatasetRegistry();
    const loader = createBoundedModeLruLoader();
    const ownerA1 = buildDerivedDatasetOwnerKey({ api, sessionScopeKey: scopeA1 });
    const dsA1 = registry.register({
      cacheKey: "eigen-a1",
      label: "A@1 Modes",
      ownerKey: ownerA1,
      parentSourceId: sourceIdA1,
      parentSourceKind: "active-study",
      datasetKind: "eigen_spectrum",
      recipe: {
        kind: "single-trajectory",
        spec: {
          path: "/a1/m.zarr",
          baseline: "initial",
          roi_crop_absorber: false,
          window: "hann",
          zero_pad_factor: 1,
          component: "mz",
          operation: "temporal_fft",
          persist_to_results: false,
        },
      },
      payload: {
        modes: [{ id: "mode-a1", label: "A@1 1 GHz", frequency_real_hz: 1.0e9 }],
      },
    });

    // Under A@1, bundle resolves A@1's 1 GHz mode cleanly.
    const bundleA1 = resolveEigensolveBundle({
      activeSource: {
        kind: "active-study",
        id: sourceIdA1,
        sessionId: "sess-a",
        runId: "run-1",
        status: "completed",
        label: "Study A@1",
      },
      activeDerivedDatasetId: null,
      registry,
      loader,
      sortBy: "frequency",
      selectedModeId: null,
      allowClientStiffnessEstimate: false,
      material: DEFAULT_PERMALLOY_PARAMS,
      api,
    });
    expect(bundleA1.activeDerivedDataset?.id).toBe(dsA1.id);
    expect(bundleA1.sortedModes.map((m) => m.id)).toEqual(["mode-a1"]);

    // Transition SAME sessionId "sess-a" and runId "run-1" to A@2.
    api.setSessionScopeKey(scopeA2);

    const bundleA2NoSource = resolveEigensolveBundle({
      activeSource: null,
      activeDerivedDatasetId: null,
      registry,
      loader,
      sortBy: "frequency",
      selectedModeId: null,
      allowClientStiffnessEstimate: false,
      material: DEFAULT_PERMALLOY_PARAMS,
      api,
    });
    expect(bundleA2NoSource.activeDerivedDataset).toBeNull();
    expect(bundleA2NoSource.sortedModes).toEqual([]);

    const bundleA2NewSource = resolveEigensolveBundle({
      activeSource: {
        kind: "active-study",
        id: sourceIdA2,
        sessionId: "sess-a",
        runId: "run-1",
        status: "completed",
        label: "Study A@2",
      },
      activeDerivedDatasetId: dsA1.id,
      registry,
      loader,
      sortBy: "frequency",
      selectedModeId: null,
      allowClientStiffnessEstimate: false,
      material: DEFAULT_PERMALLOY_PARAMS,
      api,
    });
    expect(bundleA2NewSource.activeDerivedDataset).toBeNull();
    expect(bundleA2NewSource.sortedModes).toEqual([]);
  });

  it("scopes OverlapMatrixCard bulkLoadProgress and Cancel to the active workspace and aborts in-flight loads on workspace switch", async () => {
    const dom = installSimulationPreparationTestDom();
    eigensolveModuleStore.reset();

    const apiA = new ControlRoomApi({
      baseUrl: "https://bulk-a.example/api",
      sessionId: "sess-a",
      expectedApiInstance: null,
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
    });
    const apiB = new ControlRoomApi({
      baseUrl: "https://bulk-b.example/api",
      sessionId: "sess-b",
      expectedApiInstance: null,
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
    });
    apiA.setSessionScopeKey("session=sess-a&epoch=ep-a1&request_scope_epoch=inst-a%3A1");
    apiB.setSessionScopeKey("session=sess-b&epoch=ep-b1&request_scope_epoch=inst-b%3A1");

    let signalA: AbortSignal | undefined;
    let releaseFetchA!: () => void;
    let markFetchAStarted!: () => void;
    const fetchAGate = new Promise<void>((resolve) => {
      releaseFetchA = resolve;
    });
    const fetchAStarted = new Promise<void>((resolve) => {
      markFetchAStarted = resolve;
    });

    const loader = createBoundedModeLruLoader({
      maxModes: 8,
      maxBytes: 1024 * 1024,
      fetcher: async (_req, signal) => {
        signalA = signal;
        markFetchAStarted();
        await fetchAGate;
        if (signal?.aborted) {
          throw new DOMException("Aborted", "AbortError");
        }
        return makeCircularVector(16);
      },
    });

    const modeA: EigenModeEntry = {
      id: "mode-a-0",
      label: "Mode A0",
      frequencyGHz: 4.5,
      dampingRateGHz: 0.05,
      runId: "run-a",
      quantityId: "eigen_mode_0",
      hasSpatialVector: true,
    };
    const modeB: EigenModeEntry = {
      id: "mode-b-0",
      label: "Mode B0",
      frequencyGHz: 8.2,
      dampingRateGHz: 0.05,
      runId: "run-b",
      quantityId: "eigen_mode_0",
      hasSpatialVector: true,
    };

    const sourceA = {
      kind: "active-study" as const,
      id: buildActiveStudySourceId({
        apiBaseUrl: apiA.getBaseUrl(),
        sessionId: "sess-a",
        runId: "run-a",
        sessionScopeKey: apiA.getSessionScopeKey(),
      }),
      sessionId: "sess-a",
      runId: "run-a",
      status: "completed" as const,
      label: "Study A",
    };
    const sourceB = {
      kind: "active-study" as const,
      id: buildActiveStudySourceId({
        apiBaseUrl: apiB.getBaseUrl(),
        sessionId: "sess-b",
        runId: "run-b",
        sessionScopeKey: apiB.getSessionScopeKey(),
      }),
      sessionId: "sess-b",
      runId: "run-b",
      status: "completed" as const,
      label: "Study B",
    };

    const bundleA = resolveEigensolveBundle({
      activeSource: sourceA,
      activeDerivedDatasetId: null,
      registry: createDerivedDatasetRegistry(),
      loader,
      sortBy: "frequency",
      selectedModeId: modeA.id,
      allowClientStiffnessEstimate: false,
      material: DEFAULT_PERMALLOY_PARAMS,
      explicitModes: [modeA],
      api: apiA,
    });
    const bundleB = resolveEigensolveBundle({
      activeSource: sourceB,
      activeDerivedDatasetId: null,
      registry: createDerivedDatasetRegistry(),
      loader,
      sortBy: "frequency",
      selectedModeId: modeB.id,
      allowClientStiffnessEstimate: false,
      material: DEFAULT_PERMALLOY_PARAMS,
      explicitModes: [modeB],
      api: apiB,
    });

    const kernelA = {
      api: apiA,
      analysisContext: createAnalysisContextStore(),
      derivedDatasets: createDerivedDatasetRegistry(),
    } as unknown as KernelApi;
    const kernelB = {
      api: apiB,
      analysisContext: createAnalysisContextStore(),
      derivedDatasets: createDerivedDatasetRegistry(),
    } as unknown as KernelApi;

    const containerA = dom.document.createElement("div");
    const containerB = dom.document.createElement("div");
    dom.document.body.appendChild(containerA);
    dom.document.body.appendChild(containerB);
    const rootA = createRoot(containerA as unknown as Element);
    const rootB = createRoot(containerB as unknown as Element);

    try {
      await act(async () => {
        rootA.render(
          <KernelContext.Provider value={kernelA}>
            <OverlapMatrixCard bundle={bundleA} loader={loader} />
          </KernelContext.Provider>,
        );
      });

      const loadBtnA = findElement(
        containerA,
        (el) => el.tagName === "BUTTON" && el.textContent.includes("Load Modes"),
        "Load Modes button A",
      );
      await act(async () => {
        loadBtnA.click();
      });
      await fetchAStarted;
      await act(async () => {
        await Promise.resolve();
      });

      // Workspace A renders its own running progress bar and Cancel button.
      expect(containerA.textContent).toContain("Cancel");
      expect(containerA.textContent).toContain("Loading spatial mode vectors");
      expect(signalA?.aborted).toBe(false);

      // Even while Workspace A is still mounted & running, Workspace B MUST NOT render A's progress/Cancel!
      await act(async () => {
        rootB.render(
          <KernelContext.Provider value={kernelB}>
            <OverlapMatrixCard bundle={bundleB} loader={loader} />
          </KernelContext.Provider>,
        );
      });
      expect(containerB.textContent).not.toContain("Cancel");
      expect(containerB.textContent).not.toContain("Loading spatial mode vectors");
      expect(containerB.textContent).toContain("Load Modes");

      // Unmounting Workspace A aborts Workspace A's in-flight AbortSignal cleanly.
      await act(async () => {
        rootA.unmount();
      });
      expect(signalA?.aborted).toBe(true);

      // Workspace B still renders clean idle state without A's cancelled notice.
      expect(containerB.textContent).not.toContain("Bulk mode load cancelled");
      expect(containerB.textContent).not.toContain("Cancel");
    } finally {
      releaseFetchA();
      await act(async () => {
        rootB.unmount();
      });
      eigensolveModuleStore.reset();
      dom.restore();
    }
  });

  it("paginates native eigen_spectrum items across next_cursor and preserves dataset stage_id", async () => {
    const requestedCursors: Array<string | undefined> = [];
    const result = await loadNativeEigenModesForSource(
      {
        kind: "saved-run",
        id: "saved-run:big-eigen",
        runId: "big-eigen",
        label: "Eigensolve #1",
        discretization: "fem",
      },
      {
        fetchDatasets: async () => ({
          schema_version: "analysis_result_dataset_catalog.v1",
          run_id: "big-eigen",
          items: [
            {
              dataset_id: "ds-eigen-main",
              stage_id: "stage-eigen-gamma",
              dataset_revision: "rev-1",
              product_kind: "modal_eigen",
              title: "Modal Eigenmodes",
              run_id: "big-eigen",
              item_count: 3,
              sample_count: 1,
              manifest_resource_key: "k",
              status: { availability: "ready", completeness: "complete", qualification: "verified" },
            },
          ],
        } as unknown as Awaited<ReturnType<NonNullable<Parameters<typeof loadNativeEigenModesForSource>[1]>["fetchDatasets"]>>),
        fetchDatasetItems: async (_runId, _datasetId, query) => {
          requestedCursors.push(query?.cursor);
          if (!query?.cursor) {
            return {
              dataset_id: "ds-eigen-main",
              items: [
                { mode_index: 0, frequency_hz: 1.0e9 },
                { mode_index: 1, frequency_hz: 1.2e9 },
              ],
              next_cursor: "page-2",
            } as unknown as Awaited<ReturnType<NonNullable<Parameters<typeof loadNativeEigenModesForSource>[1]>["fetchDatasetItems"]>>;
          }
          return {
            dataset_id: "ds-eigen-main",
            items: [{ mode_index: 2, frequency_hz: 1.5e9 }],
            next_cursor: null,
          } as unknown as Awaited<ReturnType<NonNullable<Parameters<typeof loadNativeEigenModesForSource>[1]>["fetchDatasetItems"]>>;
        },
      },
    );

    expect(requestedCursors).toEqual([undefined, "page-2"]);
    expect(result.datasetId).toBe("ds-eigen-main");
    expect(result.modes.length).toBe(3);
    expect(result.modes[0]?.stageId).toBe("stage-eigen-gamma");
    expect(result.modes[2]?.stageId).toBe("stage-eigen-gamma");
  });

  it("displays 5-state modal publication honesty (Recovered tooltip, Incomplete window counts from solver.v1, fallback, failed, empty, solving) in EigensolveCenterWorkspace", async () => {
    const dom = installSimulationPreparationTestDom();
    const originalCreateElement = dom.document.createElement.bind(dom.document);
    dom.document.createElement = ((tagName: string) => {
      const el = originalCreateElement(tagName);
      if (tagName.toLowerCase() === "canvas") {
        (el as unknown as { getContext?: () => null }).getContext = () => null;
      }
      return el;
    }) as typeof dom.document.createElement;

    let solverMode: "certified" | "spectrum_only" = "certified";
    const api = new ControlRoomApi({
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
      baseUrl: "https://eigen-honesty.example/api",
      expectedApiInstance: null,
      sessionId: "S1",
      fetchImpl: async (input) => {
        const url =
          typeof input === "string"
            ? input
            : input instanceof URL
              ? input.toString()
              : input.url;
        if (url.endsWith("/eigen/diagnostics/solver.v1")) {
          if (solverMode === "spectrum_only") {
            return new Response(JSON.stringify({ detail: "Not found" }), { status: 404 });
          }
          return new Response(
            JSON.stringify({
              schema_version: "analysis_frequency_domain_eigen_solver_diagnostics.v1",
              payload: {
                window_complete: false,
                frequency_window_complete: false,
                truncated_by_requested_count: true,
                certified_mode_count: 230,
                accepted_mode_count: 160,
                requested_mode_count: 160,
                spectrum_completeness: "incomplete_window",
                mode_count: 160,
              },
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        if (url.endsWith("/eigen/spectrum.v2")) {
          return new Response(
            JSON.stringify({
              schema_version: "analysis_frequency_domain_eigen_spectrum.v1",
              payload: {
                window_complete: false,
                spectrum_completeness: "incomplete_window",
                mode_count: 160,
              },
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        if (url.endsWith("/datasets")) {
          return new Response(
            JSON.stringify({
              schema_version: "analysis_result_dataset_catalog.v1",
              run_id: "cofeb-160",
              items: [
                {
                  dataset_id: "modal-eigen-cofeb",
                  dataset_revision: "rev-1",
                  product_kind: "modal_eigen",
                  title: "CoFeB Modal Eigenmodes",
                  run_id: "cofeb-160",
                  item_count: 2,
                  sample_count: 1,
                },
              ],
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        if (url.includes("/items")) {
          const isEmptyRun = url.includes("cofeb-empty");
          return new Response(
            JSON.stringify({
              dataset_id: "modal-eigen-cofeb",
              items: isEmptyRun
                ? []
                : [
                    {
                      item_id: "sample-0000/mode-0000",
                      item_kind: "eigen_mode",
                      sample_id: "sample-0000",
                      mode_index: 0,
                      frequency_hz: 12.1e9,
                    },
                    {
                      item_id: "sample-0000/mode-0001",
                      item_kind: "eigen_mode",
                      sample_id: "sample-0000",
                      mode_index: 1,
                      frequency_hz: 13.4e9,
                    },
                  ],
              next_cursor: null,
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        return new Response("{}", { status: 404 });
      },
    });

    const baseCatalogRun: AnalysisRunCatalogItem = {
      run_id: "cofeb-160",
      project_id: "proj-1",
      session_id: "S1",
      label: "CoFeB 160 Recovered",
      lifecycle: "failed",
      recovery_status: "recovered",
      recovered_generation_id: "gen-cofeb-rec-160",
      failure_reason: "Post-solver timeout",
      backend: "fem",
      device: "gpu",
      precision: "double",
      is_active_session_run: true,
      can_delete: false,
      capabilities: {
        has_fourier_spectrum: true,
        has_eigenmodes: true,
        has_response: false,
        has_hysteresis: false,
        has_tables: false,
      },
      mode_count: 160,
      saved_mode_count: 160,
      k_point_count: 1,
      tasks: [],
    };

    const store = createAnalysisContextStore();
    const derived = createDerivedDatasetRegistry();
    store.setActiveSource({
      kind: "saved-run",
      id: "saved-run:cofeb-160",
      runId: "cofeb-160",
      label: "Eigensolve #1",
      discretization: "fem",
      status: "completed",
      capabilities: {
        hasFourierSpectrum: true,
        hasEigenmodes: true,
      },
    });
    analysisRunCatalogStore.setRunsForTesting([baseCatalogRun], "cofeb-160");

    const host = dom.document.createElement("div");
    dom.document.body.appendChild(host);
    const root = createRoot(host);
    const CenterWorkspace = eigensolveAnalysisPlugin.CenterWorkspace;

    const flush = async () => {
      for (let i = 0; i < 6; i += 1) {
        await act(async () => {
          await new Promise((r) => setTimeout(r, 10));
        });
      }
    };

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider
            value={
              {
                api,
                analysisContext: store,
                derivedDatasets: derived,
                commands: {
                  execute: vi.fn(),
                  subscribe: () => () => undefined,
                  getSessionScopeKey: () => null,
                },
                session: { activeSessionId: "S1" },
                project: null,
              } as unknown as KernelApi
            }
          >
            <EigensolveSyncController />
            <CenterWorkspace
              store={store}
              datasetRegistry={derived}
              isActive={true}
            />
          </KernelContext.Provider>,
        );
      });
      await flush();

      expect(host.textContent).toContain("Recovered");
      expect(host.textContent).toContain("Incomplete window: 160 / 230 certified modes");
      const recoveredBadge = Array.from(host.querySelectorAll(".fm-badge")).find((el) =>
        el.textContent?.includes("Recovered"),
      );
      const badgeTitle =
        recoveredBadge?.getAttribute("title") ?? recoveredBadge?.getAttribute("aria-label") ?? "";
      expect(badgeTitle.toLowerCase()).toContain("failed");
      expect(badgeTitle).toContain("gen-cofeb-rec-160");

      // Publication failed state displays exact banner + failure reason.
      await act(async () => {
        analysisRunCatalogStore.setRunsForTesting(
          [
            {
              ...baseCatalogRun,
              recovery_status: null,
              recovered_generation_id: null,
              failure_reason: "Shift-invert solver stalled before publication",
              mode_count: 0,
            },
          ],
          "cofeb-160",
        );
      });
      await flush();
      expect(host.textContent).toContain("Publication failed — computed modes not published");
      expect(host.textContent).toContain("Shift-invert solver stalled before publication");

      // Solving state.
      await act(async () => {
        analysisRunCatalogStore.setRunsForTesting(
          [{ ...baseCatalogRun, lifecycle: "running", recovery_status: null, mode_count: 0 }],
          "cofeb-160",
        );
      });
      await flush();
      expect(host.textContent).toContain("Solving…");

      // Published empty state.
      await act(async () => {
        eigensolveModuleStore.patchState({
          nativeModes: INITIAL_NATIVE_EIGEN_MODES_STATE,
        });
        store.setActiveSource({
          kind: "saved-run",
          id: "saved-run:cofeb-empty",
          runId: "cofeb-empty",
          label: "Eigensolve #2",
          discretization: "fem",
          status: "completed",
        });
        analysisRunCatalogStore.setRunsForTesting(
          [{ ...baseCatalogRun, run_id: "cofeb-empty", lifecycle: "succeeded", recovery_status: null, mode_count: 0 }],
          null,
        );
      });
      await flush();
      expect(host.textContent).toContain("0 modes found in window");

      // Graceful fallback when solver.v1 is 404 and spectrum.v2 has window_complete: false.
      solverMode = "spectrum_only";
      await act(async () => {
        analysisRunCatalogStore.setRunsForTesting(
          [{ ...baseCatalogRun, run_id: "cofeb-fallback", lifecycle: "succeeded", recovery_status: null, mode_count: 160 }],
          "cofeb-fallback",
        );
        store.setActiveSource({
          kind: "saved-run",
          id: "saved-run:cofeb-fallback",
          runId: "cofeb-fallback",
          label: "Eigensolve #3",
          discretization: "fem",
          status: "completed",
        });
      });
      await flush();
      expect(host.textContent).toContain("Incomplete window: 160 modes");
    } finally {
      await act(async () => {
        root.unmount();
      });
      analysisRunCatalogStore.reset();
      eigensolveModuleStore.reset();
      dom.restore();
    }
  });

  it("supports stage/dataset-focused eigensolve views and mocked kernelApi without getBaseUrl in LeftPanel and CenterWorkspace", async () => {
    const dom = installSimulationPreparationTestDom();
    const originalCreateElement = dom.document.createElement.bind(dom.document);
    dom.document.createElement = ((tagName: string) => {
      const el = originalCreateElement(tagName);
      if (tagName.toLowerCase() === "canvas") {
        (el as unknown as { getContext?: () => null }).getContext = () => null;
      }
      return el;
    }) as typeof dom.document.createElement;

    const api = new ControlRoomApi({
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
      baseUrl: "https://eigen-focus.example/api",
      expectedApiInstance: null,
      sessionId: "S-focus",
      fetchImpl: async (input) => {
        const url =
          typeof input === "string"
            ? input
            : input instanceof URL
              ? input.toString()
              : input.url;
        if (url.endsWith("/datasets")) {
          return new Response(
            JSON.stringify({
              schema_version: "analysis_result_dataset_catalog.v1",
              run_id: "focus-run",
              items: [
                {
                  dataset_id: "modal-eigen-focused",
                  stage_id: "stage-eigen-focused",
                  dataset_revision: "rev-1",
                  product_kind: "modal_eigen",
                  title: "Focused Eigenmodes",
                  run_id: "focus-run",
                  item_count: 2,
                  sample_count: 1,
                },
              ],
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        if (url.includes("/items")) {
          return new Response(
            JSON.stringify({
              dataset_id: "modal-eigen-focused",
              items: [
                {
                  item_id: "sample-0000/mode-0000",
                  item_kind: "eigen_mode",
                  sample_id: "sample-0000",
                  mode_index: 0,
                  frequency_hz: 11.1e9,
                },
                {
                  item_id: "sample-0000/mode-0001",
                  item_kind: "eigen_mode",
                  sample_id: "sample-0000",
                  mode_index: 1,
                  frequency_hz: 13.7e9,
                },
              ],
              next_cursor: null,
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        return new Response("{}", { status: 404 });
      },
    });

    const store = createAnalysisContextStore();
    const derived = createDerivedDatasetRegistry();
    store.setActiveSource({
      kind: "saved-run",
      id: "saved-run:focus-run",
      runId: "focus-run",
      label: "Focused Eigen",
      discretization: "fem",
      status: "completed",
    });
    store.patchFocus({
      datasetId: "modal-eigen-focused",
      stageId: "stage-eigen-focused",
    });

    const host = dom.document.createElement("div");
    dom.document.body.appendChild(host);
    const root = createRoot(host);
    const LeftPanel = eigensolveAnalysisPlugin.LeftPanel;
    const CenterWorkspace = eigensolveAnalysisPlugin.CenterWorkspace;

    const flush = async () => {
      for (let i = 0; i < 6; i += 1) {
        await act(async () => {
          await new Promise((r) => setTimeout(r, 10));
        });
      }
    };

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider
            value={
              {
                api,
                analysisContext: store,
                derivedDatasets: derived,
                commands: {
                  execute: vi.fn(),
                  subscribe: () => () => undefined,
                  getSessionScopeKey: () => null,
                },
                session: { activeSessionId: "S-focus" },
                project: null,
              } as unknown as KernelApi
            }
          >
            <LeftPanel store={store} datasetRegistry={derived} isActive={true} />
            <EigensolveSyncController />
            <CenterWorkspace store={store} datasetRegistry={derived} isActive={true} />
          </KernelContext.Provider>,
        );
      });
      await flush();

      expect(host.textContent).toContain("2 modes");
      expect(host.textContent).toContain("11.10");
      expect(host.textContent).toContain("13.70");
      expect(host.textContent).not.toContain("0 modes found in window");

      // Re-render with a mocked kernelApi omitting getBaseUrl() -> must not throw TypeError.
      const bareApi = {
        getActiveSessionId: () => "S-focus",
        getSessionScopeKey: () => null,
      } as unknown as KernelApi["api"];
      await act(async () => {
        root.render(
          <KernelContext.Provider
            value={
              {
                api: bareApi,
                analysisContext: store,
                derivedDatasets: derived,
                commands: {
                  execute: vi.fn(),
                  subscribe: () => () => undefined,
                  getSessionScopeKey: () => null,
                },
                session: { activeSessionId: "S-focus" },
                project: null,
              } as unknown as KernelApi
            }
          >
            <LeftPanel store={store} datasetRegistry={derived} isActive={true} />
            <EigensolveSyncController />
            <CenterWorkspace store={store} datasetRegistry={derived} isActive={true} />
          </KernelContext.Provider>,
        );
      });
      await flush();
      expect(host.textContent).toContain("Visual Mode Thumbnail Strip");
    } finally {
      await act(async () => {
        root.unmount();
      });
      analysisRunCatalogStore.reset();
      eigensolveModuleStore.reset();
      dom.restore();
    }
  });

  it("reloads native eigenmodes automatically when an already-open failed run transitions to recovered", async () => {
    const dom = installSimulationPreparationTestDom();
    const originalCreateElement = dom.document.createElement.bind(dom.document);
    dom.document.createElement = ((tagName: string) => {
      const el = originalCreateElement(tagName);
      if (tagName.toLowerCase() === "canvas") {
        (el as unknown as { getContext?: () => null }).getContext = () => null;
      }
      return el;
    }) as typeof dom.document.createElement;

    let recoveredOnServer = false;
    const api = new ControlRoomApi({
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
      baseUrl: "https://eigen-recover.example/api",
      expectedApiInstance: null,
      sessionId: "S-recover",
      fetchImpl: async (input) => {
        const url =
          typeof input === "string"
            ? input
            : input instanceof URL
              ? input.toString()
              : input.url;
        if (!recoveredOnServer) {
          return new Response(JSON.stringify({ detail: "not published yet" }), { status: 404 });
        }
        if (url.endsWith("/datasets")) {
          return new Response(
            JSON.stringify({
              schema_version: "analysis_result_dataset_catalog.v1",
              run_id: "recover-run-1",
              items: [
                {
                  dataset_id: "modal-eigen-recovered",
                  stage_id: "eigen",
                  dataset_revision: "rev-rec-1",
                  product_kind: "modal_eigen",
                  title: "Recovered Modes",
                  run_id: "recover-run-1",
                  item_count: 1,
                  sample_count: 1,
                },
              ],
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        if (url.includes("/items")) {
          return new Response(
            JSON.stringify({
              dataset_id: "modal-eigen-recovered",
              items: [
                {
                  item_id: "sample-0000/mode-0000",
                  item_kind: "eigen_mode",
                  sample_id: "sample-0000",
                  mode_index: 0,
                  frequency_hz: 7.42e9,
                },
              ],
              next_cursor: null,
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        return new Response("{}", { status: 404 });
      },
    });

    const store = createAnalysisContextStore();
    const derived = createDerivedDatasetRegistry();
    const failedRun = {
      run_id: "recover-run-1",
      label: "CoFeB Recoverable",
      lifecycle: "failed",
      recovery_status: null,
      failure_reason: "Post-solver publication failure",
      stage_kinds: ["eigenmodes"],
      is_active_session_run: false,
      can_delete: true,
      capabilities: {
        has_fourier_spectrum: false,
        has_eigenmodes: false,
        has_response: false,
        has_hysteresis: false,
        has_tables: false,
      },
      tasks: [],
    };
    analysisRunCatalogStore.setRunsForTesting([failedRun], "recover-run-1");
    store.setActiveSource({
      kind: "saved-run",
      id: "saved-run:recover-run-1",
      runId: "recover-run-1",
      label: "CoFeB Recoverable",
      discretization: "fem",
      status: "completed",
    });

    const host = dom.document.createElement("div");
    dom.document.body.appendChild(host);
    const root = createRoot(host);
    const CenterWorkspace = eigensolveAnalysisPlugin.CenterWorkspace;

    const flush = async () => {
      for (let i = 0; i < 6; i += 1) {
        await act(async () => {
          await new Promise((r) => setTimeout(r, 10));
        });
      }
    };

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider
            value={
              {
                api,
                analysisContext: store,
                derivedDatasets: derived,
                commands: {
                  execute: vi.fn(),
                  subscribe: () => () => undefined,
                  getSessionScopeKey: () => null,
                },
                session: { activeSessionId: "S-recover" },
                project: null,
              } as unknown as KernelApi
            }
          >
            <EigensolveSyncController />
            <CenterWorkspace store={store} datasetRegistry={derived} isActive={true} />
          </KernelContext.Provider>,
        );
      });
      await flush();

      expect(host.textContent).toContain("Publication failed");
      expect(host.textContent).not.toContain("7.42");

      // Simulate recovery completing for the exact same open run without reselecting source.
      recoveredOnServer = true;
      await act(async () => {
        analysisRunCatalogStore.setRunsForTesting(
          [
            {
              ...failedRun,
              recovery_status: "recovered",
              recovered_generation_id: "sha256:recoveredgen",
              mode_count: 1,
              saved_mode_count: 1,
              capabilities: {
                ...failedRun.capabilities,
                has_eigenmodes: true,
              },
            },
          ],
          "recover-run-1",
        );
      });
      await flush();

      expect(host.textContent).toContain("Recovered");
      expect(host.textContent).toContain("7.42");
    } finally {
      await act(async () => {
        root.unmount();
      });
      analysisRunCatalogStore.reset();
      eigensolveModuleStore.reset();
      dom.restore();
    }
  });

  it("classifies k=0 and multi-k dispersion and enriches spectrum.v3 metadata", async () => {
    const loaded = await loadNativeEigenModesForSource(
      {
        kind: "active-study",
        id: "active-study:run-k0",
        sessionId: "sess-1",
        runId: "run-k0",
        status: "completed",
        label: "Py Antidot k=0",
        discretization: "fem",
      },
      {
        fetchDatasets: async () =>
          ({
            schema_version: "1",
            run_id: "run-k0",
            items: [
              { dataset_id: "ds-k0", product_kind: "modal_eigen", title: "Modal eigen spectrum" },
            ],
          }) as never,
        fetchDatasetItems: async () =>
          ({
            schema_version: "1",
            run_id: "run-k0",
            dataset_id: "ds-k0",
            items: [
              {
                item_id: "sample-0000/mode-0000",
                item_kind: "eigen_mode",
                sample_id: "k-sample-0000",
                display_index: 0,
                frequency_hz: 5.26e9,
              },
              {
                item_id: "sample-0000/mode-0001",
                item_kind: "eigen_mode",
                sample_id: "k-sample-0000",
                display_index: 1,
                frequency_hz: 8.86e9,
              },
            ],
          }) as never,
        fetchDatasetManifest: async () =>
          ({
            axes: [
              {
                axis_id: "wavevector",
                role: "wavevector",
                inline_values: [{ token: "k-sample-0000", vector3_si: [0, 0, 0], label: "k-sample-0000" }],
              },
            ],
          }) as never,
        fetchSpectrumV3: async () =>
          ({
            status: "ready",
            payload: {
              samples: [
                {
                  sample_id: "k-sample-0000",
                  sample_index: 0,
                  label: "Γ",
                  k_vector: [0, 0, 0],
                  external_field_a_per_m: [79577.47154594767, 0, 0],
                  modes: [
                    {
                      mode_id: "sample-0000/mode-0000",
                      raw_mode_index: 0,
                      frequency_hz: 5.26e9,
                      dominant_polarization: "ip",
                      residual_relative_l2: 1.1e-15,
                      component_participation: { global: { x: 0.05, y: 0.8, z: 0.15 } },
                    },
                    {
                      mode_id: "sample-0000/mode-0001",
                      raw_mode_index: 1,
                      frequency_hz: 8.86e9,
                      dominant_polarization: "ip",
                      residual_relative_l2: 1.4e-15,
                      component_participation: { global: { x: 0.01, y: 0.85, z: 0.14 } },
                    },
                  ],
                },
              ],
            },
          }) as never,
      },
    );

    expect(loaded.modes).toHaveLength(2);
    expect(loaded.modes[0]!.sampleLabel).toBe("Γ");
    expect(loaded.modes[0]!.kVectorRadPerM).toEqual([0, 0, 0]);
    expect(loaded.modes[0]!.externalFieldMT).toBeCloseTo(100.0, 2);
    expect(loaded.modes[0]!.componentParticipation?.y).toBeCloseTo(0.8, 5);

    const k0Ctx = resolveEigenSpectrumContext(loaded.modes);
    expect(k0Ctx.kind).toBe("k0_fmr");
    expect(k0Ctx.shortBadge).toBe("k = 0 · FMR");
    expect(k0Ctx.hasComponentParticipation).toBe(true);
    expect(k0Ctx.externalFieldMT).toBeCloseTo(100.0, 2);

    const dispCtx = resolveEigenSpectrumContext([
      loaded.modes[0]!,
      { ...loaded.modes[1]!, sampleId: "k-sample-0001", sampleIndex: 1, sampleLabel: "X", kVectorRadPerM: [1e7, 0, 0] },
    ]);
    expect(dispCtx.kind).toBe("dispersion");
    expect(dispCtx.shortBadge).toBe("Dispersion f(k)");

  });

  it("uses the requested run's V2 spectrum and Fourier peaks when its live V3 belongs to a different run", async () => {
    const source = {
      kind: "active-study", id: "active-study:current", runId: "current",
      sessionId: "s-A", status: "completed", label: "Current",
    } as const;
    const spectrum = (version: 2 | 3, owner: string) => ({
      status: "ready", run_id: owner, session_id: "s-A", generation_id: "g-A", stage_id: "eig",
      artifact_path: `eigen/spectrum.v${version}.json`, resource_key: "eigen-spectrum",
      schema_version: `frequency_domain_eigen_spectrum.v${version}`,
      payload: {
        schema_version: `eigen_spectrum.v${version}`, sample_count: 2, mode_count: 1,
        samples: [0, 1].map((sample) => ({
          sample_id: `k-${sample}`, sample_index: sample, label: sample ? "X" : "Γ",
          k_vector: [sample * 2e7, 0, 0],
          modes: [{
            mode_id: `sample-${sample}/mode-0`, raw_mode_index: 0, branch_id: 17,
            frequency_hz: (1 + sample) * 1e9, residual_relative_l2: 1e-8,
            mode_field_available: sample === 1,
            mode_field_id: sample ? "analysis:eigen:sample-0001:mode-0000" : null,
            component_participation: { status: "unavailable", global: null },
          }],
        })),
      },
    });
    const loadV2 = vi.fn(async () => spectrum(2, "run-A"));
    const fourier = {
      status: "ready", run_id: "run-A", session_id: "s-A", generation_id: "g-A",
      schema_version: "frequency_domain_eigen_fourier_spectrum.v1",
      artifact_path: "eigen/fourier_spectrum.v1.json", resource_key: "fourier",
      payload: {
        schema_version: "eigen_fourier_spectrum.v1", sample_index: 0, weighting: "fem_volume",
        k_vectors_rad_per_m: [[0, 0, 0], [1e6, 0, 0]],
        modes: [{ mode_index: 0, frequency_hz: 1e9, intensity_total: [0, 2] }],
      },
    };
    const deps = {
      fetchDatasets: async () => ({ run_id: "run-A", items: [] }) as never,
      fetchSpectrumV3: async () => spectrum(3, "run-B") as never,
      fetchSpectrumV2: loadV2,
      fetchFourierSpectrumV1: vi.fn(async () => fourier),
    };
    const loaded = await loadNativeEigenModesForSource(source, deps);
    expect(loadV2).toHaveBeenCalledWith("run-A", undefined, undefined);
    expect(deps.fetchFourierSpectrumV1).toHaveBeenCalledWith("run-A", undefined, undefined);
    expect(loaded.modes.map((m) => [m.runId, m.stageId, m.sampleLabel, m.kVectorRadPerM, m.branchId, m.hasSpatialVector]))
      .toEqual([["run-A", "eig", "Γ", [0, 0, 0], "17", false], ["run-A", "eig", "X", [2e7, 0, 0], "17", true]]);
    expect(loaded.modes[0]!.fourierPeak?.peakKRadPerUm).toBe(1);
    expect(loaded.modes[1]!.fourierPeak).toBeUndefined();

    const noRunV2 = vi.fn(async () => spectrum(2, "run-A"));
    const fromV3 = await loadNativeEigenModesForSource(source, {
      ...deps, fetchSpectrumV3: async () => spectrum(3, "run-A") as never, fetchSpectrumV2: noRunV2,
      fetchFourierSpectrumV1: async () => ({ ...fourier, generation_id: "outdated" }),
    });
    expect(noRunV2).not.toHaveBeenCalled();
    expect(fromV3.modes).toHaveLength(2);
    expect(fromV3.modes.every((mode) => mode.fourierPeak === undefined)).toBe(true);
  });

  it("does not deadlock under React StrictMode with sibling Eigensolve panels mounted and falls back to run-scoped fourier-spectrum.v1 when datasets are empty", async () => {
    const dom = installSimulationPreparationTestDom();
    eigensolveModuleStore.reset();
    analysisRunCatalogStore.reset();

    const api = new ControlRoomApi({
      baseUrl: "https://eigen-strict.example/api",
      expectedApiInstance: null,
      sessionId: "S-2holes",
      fetchImpl: async (input) => {
        const url =
          typeof input === "string"
            ? input
            : input instanceof URL
              ? input.toString()
              : input.url;
        if (url.includes("/datasets") && !url.includes("/items")) {
          return new Response(
            JSON.stringify({
              schema_version: "analysis_result_dataset_catalog.v1",
              run_id: "run-2holes-160",
              items: [],
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        if (url.includes("/frequency-domain/eigen/fourier-spectrum.v1")) {
          return new Response(
            JSON.stringify({
              schema_version: "frequency_domain_eigen_fourier_spectrum.v1",
              status: "ready",
              artifact_path: "eigen/fourier_spectrum.v1.json",
              resource_key: "frequency-domain/eigen/fourier-spectrum.v1",
              payload: {
                schema_version: "eigen_fourier_spectrum.v1",
                weighting: "fem_volume",
                components: ["x", "y", "z"],
                k_vectors_rad_per_m: [[0, 0, 0]],
                modes: [
                  { mode_index: 0, frequency_hz: 0.40e9, intensity_total: [1.0] },
                  { mode_index: 1, frequency_hz: 0.58e9, intensity_total: [0.8] },
                  { mode_index: 2, frequency_hz: 0.72e9, intensity_total: [0.6] },
                ],
              },
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        return new Response("{}", { status: 404 });
      },
    });

    const store = createAnalysisContextStore();
    const derived = createDerivedDatasetRegistry();
    const catalogRun: AnalysisRunCatalogItem = {
      run_id: "run-2holes-160",
      session_id: "S-2holes",
      session_name: "cofeb_2300x700_2holes_h16",
      label: "Run 2holes",
      lifecycle: "succeeded",
      is_active_session_run: true,
      can_delete: true,
      mode_count: 3,
      saved_mode_count: 2,
      saved_mode_indices: [0, 1],
      saved_mode_indices_by_sample: { "0": [0], "2": [1] },
      capabilities: {
        has_fourier_spectrum: true,
        has_eigenmodes: true,
        has_response: false,
        has_hysteresis: false,
        has_tables: true,
      },
      tasks: [],
    };
    analysisRunCatalogStore.setRunsForTesting([catalogRun], "run-2holes-160", "S-2holes");
    store.setActiveSource({
      kind: "saved-run",
      id: "saved-run:run-2holes-160",
      runId: "run-2holes-160",
      sessionId: "S-2holes",
      label: "Eigensolve #1",
      discretization: "fem",
    });

    const host = dom.document.createElement("div");
    dom.document.body.appendChild(host);
    const root = createRoot(host);
    const LeftPanel = eigensolveAnalysisPlugin.LeftPanel;
    const CenterWorkspace = eigensolveAnalysisPlugin.CenterWorkspace;

    try {
      await act(async () => {
        root.render(
          <StrictMode>
            <KernelContext.Provider
              value={
                {
                  api,
                  analysisContext: store,
                  derivedDatasets: derived,
                  commands: {
                    execute: vi.fn(),
                    subscribe: () => () => undefined,
                    getSessionScopeKey: () => null,
                  },
                  session: { activeSessionId: "S-2holes" },
                  project: null,
                } as unknown as KernelApi
              }
            >
              <EigensolveSyncController />
              <LeftPanel store={store} datasetRegistry={derived} isActive={true} />
              <CenterWorkspace store={store} datasetRegistry={derived} isActive={true} />
            </KernelContext.Provider>
          </StrictMode>,
        );
      });
      for (let i = 0; i < 6; i += 1) {
        await act(async () => {
          await new Promise((r) => setTimeout(r, 10));
        });
      }

      const nativeState = eigensolveModuleStore.get().nativeModes;
      expect(nativeState.status).toBe("ready");
      expect(nativeState.modes).toHaveLength(3);
      expect(nativeState.modes[0]!.hasSpatialVector).toBe(true);
      expect(nativeState.modes[0]!.quantityId).toBe("analysis:eigen:sample-0000:mode-0000");
      expect(nativeState.modes[1]!.hasSpatialVector).toBe(false);
      expect(nativeState.modes[2]!.hasSpatialVector).toBe(false);
      expect(host.textContent).not.toContain("No eigenmode dataset loaded for the current source.");
      expect(host.textContent).toContain("0.40");
      expect(host.textContent).toContain("0.72");
    } finally {
      await act(async () => {
        root.unmount();
      });
      analysisRunCatalogStore.reset();
      eigensolveModuleStore.reset();
      dom.restore();
    }
  });

  it("discards in-flight Run A eigenmodes after panel unmount and source switch to Run B without poisoning activeResultFieldRef", async () => {
    const dom = installSimulationPreparationTestDom();
    eigensolveModuleStore.reset();
    analysisRunCatalogStore.reset();

    let releaseRunA!: (res: Response) => void;
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:13009",
      sessionId: "S-1",
      fetchImpl: async (input) => {
        const url =
          typeof input === "string"
            ? input
            : input instanceof URL
              ? input.toString()
              : input.url;
        if (url.includes("/v2/analysis/runs/run-A/datasets")) {
          return new Promise<Response>((resolve) => {
            releaseRunA = resolve;
          });
        }
        return new Response(JSON.stringify({ items: [] }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      },
    });
    const store = createAnalysisContextStore();
    const derived = createDerivedDatasetRegistry();
    store.setActiveSource({
      kind: "saved-run",
      id: "saved-run:run-A",
      runId: "run-A",
      sessionId: "S-1",
      label: "Run A",
      discretization: "fem",
    });

    const host = dom.document.createElement("div");
    dom.document.body.appendChild(host);
    const root = createRoot(host);
    const CenterWorkspace = eigensolveAnalysisPlugin.CenterWorkspace;

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider
            value={
              {
                api,
                analysisContext: store,
                derivedDatasets: derived,
                commands: {
                  execute: vi.fn(),
                  subscribe: () => () => undefined,
                  getSessionScopeKey: () => null,
                },
                session: { activeSessionId: "S-1" },
                project: null,
              } as unknown as KernelApi
            }
          >
            <EigensolveSyncController />
            <CenterWorkspace store={store} datasetRegistry={derived} isActive={true} />
          </KernelContext.Provider>,
        );
      });

      expect(typeof releaseRunA).toBe("function");

      // Unmount all Eigensolve panels, then switch activeSource to Run B before Run A settles.
      await act(async () => {
        root.unmount();
      });
      store.setActiveSource({
        kind: "saved-run",
        id: "saved-run:run-B",
        runId: "run-B",
        sessionId: "S-1",
        label: "Run B",
        discretization: "fem",
      });

      releaseRunA(
        new Response(
          JSON.stringify({
            run_id: "run-A",
            items: [
              {
                dataset_id: "eigen_spectrum",
                product_kind: "eigen_spectrum",
                title: "Eigenmodes A",
              },
            ],
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        ),
      );
      for (let i = 0; i < 6; i += 1) {
        await new Promise((r) => setTimeout(r, 10));
      }

      // Run A MUST NOT bind any mode or field ref onto Run B's context.
      expect(store.get().activeResultFieldRef).toBeNull();
      expect(eigensolveModuleStore.get().nativeModes.modes).toHaveLength(0);
    } finally {
      analysisRunCatalogStore.reset();
      eigensolveModuleStore.reset();
      dom.restore();
    }
  });

  it("enriches k=0 modes with Fourier peak wavevectors, sorts by k, and preserves sampleIndex/kVectorRadPerM in field refs", async () => {
    const loaded = await loadNativeEigenModesForSource(
      {
        kind: "saved-run",
        id: "run:cofeb-ft-k",
        runId: "cofeb-ft-k",
        label: "CoFeB 2300x700 FT",
        discretization: "fem",
      },
      {
        fetchDatasets: async () =>
          ({
            items: [{ dataset_id: "ds-eig", product_kind: "modal_eigen", title: "Modal eigen spectrum" }],
          }) as never,
        fetchDatasetItems: async () =>
          ({
            items: [
              {
                item_id: "sample-0000:mode-0000",
                item_kind: "eigen_mode",
                sample_id: "k-sample-0000",
                sample_index: 0,
                display_index: 0,
                mode_index: 0,
                frequency_hz: 0.95e9,
                k_rad_per_m: [0, 0, 0],
                field_ref: { field_id: "analysis:eigen:sample-0000:mode-0000" },
              },
              {
                item_id: "sample-0000:mode-0001",
                item_kind: "eigen_mode",
                sample_id: "k-sample-0000",
                sample_index: 0,
                display_index: 1,
                mode_index: 1,
                frequency_hz: 1.05e9,
                k_rad_per_m: [0, 0, 0],
                field_ref: { field_id: "analysis:eigen:sample-0000:mode-0001" },
              },
            ],
          }) as never,
        fetchFourierSpectrumV1: async () =>
          ({
            status: "ready",
            payload: {
              schema_version: "eigen_fourier_spectrum.v1",
              weighting: "fem_volume",
              components: ["x", "y", "z"],
              k_vectors_rad_per_m: [
                [-30e6, 0, 0],
                [0, 0, 0],
                [30e6, 0, 0],
              ],
              modes: [
                { mode_index: 0, frequency_hz: 0.95e9, intensity_total: [0.05, 1.0, 0.05] },
                { mode_index: 1, frequency_hz: 1.05e9, intensity_total: [0.95, 0.02, 0.9] },
              ],
            },
          }) as never,
      },
    );

    expect(loaded.modes).toHaveLength(2);
    expect(loaded.modes[1]!.fourierPeak?.peakKRadPerUm).toBeCloseTo(-30, 5);
    expect(loaded.modes[1]!.fourierPeak?.isStandingMirrorPair).toBe(true);

    const ctx = resolveEigenSpectrumContext(loaded.modes);
    expect(ctx.hasFourierProjection).toBe(true);
    expect(ctx.hasWavevectorData).toBe(true);
    expect(ctx.shortBadge).toBe("k = 0 · FT k-proj");

    const sortedByK = sortEigenModes(loaded.modes, "wavevector");
    expect(sortedByK[0]!.modeIndex).toBe(1); // -30 rad/um before 0 rad/um
    expect(sortedByK[1]!.modeIndex).toBe(0);

    const ftFieldRef = buildModeFieldRef(loaded.modes[1]!, "run:cofeb-ft-k");
    expect(ftFieldRef.sampleIndex).toBe(0);
    expect(ftFieldRef.kVectorRadPerM).toEqual([-30e6, 0, 0]);
    expect(ftFieldRef.kProvenance).toBe("fourier-peak");
    expect(ftFieldRef.wavevectorLabel).toContain("FT k_x*");

    const blochMode = {
      ...loaded.modes[1]!,
      id: "sample-3:mode-0",
      sampleIndex: 3,
      sampleId: "k-sample-0003",
      sampleLabel: "DE",
      kVectorRadPerM: [0, 12e6, 0] as readonly [number, number, number],
      fourierPeak: null,
    };
    const blochFieldRef = buildModeFieldRef(blochMode, "run:bloch-k");
    expect(blochFieldRef.sampleIndex).toBe(3);
    expect(blochFieldRef.kVectorRadPerM).toEqual([0, 12e6, 0]);
    expect(blochFieldRef.kProvenance).toBe("bloch");
    expect(blochFieldRef.wavevectorLabel).toContain("k_y = 12.00");

    const contextStore = createAnalysisContextStore({
      activeSource: {
        kind: "saved-run",
        id: "run:bloch-k",
        runId: "bloch-k",
        label: "Bloch",
      },
    });
    selectEigenModeIntoContext(blochMode, contextStore);
    expect(contextStore.get().focus.sampleIndex).toBe(3);
    expect(contextStore.get().focus.kRadPerM).toEqual([0, 12e6]);
  });

  it("renders Wavevector k diagnostics and accurate Decay L_dec label for non-zero Bloch k vs Fourier k=0", () => {
    const dom = installSimulationPreparationTestDom();
    const originalCreateElement = dom.document.createElement.bind(dom.document);
    dom.document.createElement = ((tagName: string) => {
      const el = originalCreateElement(tagName);
      if (tagName.toLowerCase() === "canvas") {
        (el as unknown as { getContext?: () => null }).getContext = () => null;
      }
      return el;
    }) as typeof dom.document.createElement;
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const loader = createBoundedModeLruLoader();
    const registry = createDerivedDatasetRegistry();

    const blochBundle = resolveEigensolveBundle({
      activeSource: { kind: "saved-run", id: "run:bloch-diag", runId: "bloch-diag", label: "Bloch" },
      activeDerivedDatasetId: null,
      registry,
      loader,
      sortBy: "frequency",
      selectedModeId: "sample-1:mode-0",
      allowClientStiffnessEstimate: false,
      material: DEFAULT_PERMALLOY_PARAMS,
      explicitModes: [
        {
          id: "sample-0:mode-0",
          modeIndex: 0,
          label: "Mode 1",
          frequencyGHz: 2.0,
          eta: Number.NaN,
          veffRatio: Number.NaN,
          ipr: Number.NaN,
          ellipticityFactor: 1.4,
          alphaEff: 0.01,
          linewidthFwhmGHz: 0.05,
          qualityFactor: 40,
          lifetimeNs: 3.0,
          decayLengthUm: null,
          sampleIndex: 0,
          sampleId: "k-0",
          sampleLabel: "Γ",
          kVectorRadPerM: [0, 0, 0],
          discretization: "fem",
          hasSpatialVector: true,
        },
        {
          id: "sample-1:mode-0",
          modeIndex: 0,
          label: "Mode 1",
          frequencyGHz: 3.1,
          eta: Number.NaN,
          veffRatio: Number.NaN,
          ipr: Number.NaN,
          ellipticityFactor: 1.5,
          alphaEff: 0.011,
          linewidthFwhmGHz: 0.06,
          qualityFactor: 50,
          lifetimeNs: 2.8,
          decayLengthUm: null,
          sampleIndex: 1,
          sampleId: "k-1",
          sampleLabel: "DE",
          kVectorRadPerM: [0, 10e6, 0],
          discretization: "fem",
          hasSpatialVector: true,
        },
      ],
    });

    try {
      act(() => {
        root.render(
          <div>
            <EigenmodeSpectrumCard bundle={blochBundle} loader={loader} />
            <ModeThumbnailStrip
              modes={blochBundle.sortedModes}
              selectedModeId={blochBundle.selectedMode?.id ?? null}
              isMultiK
            />
            <OverlapMatrixCard bundle={blochBundle} loader={loader} />
          </div>,
        );
      });
      const text = container.textContent ?? "";
      expect(text).toContain("Dispersion f(k)");
      expect(text).toContain("DE · k_y=10.0");
      expect(text).toContain("Wavevector k:");
      expect(text).toContain("k_y = 10.00");
      expect(text).toContain("N/A (no v_g)");
      expect(text).not.toContain("N/A (k = 0)");

      // Also verify Fourier-projected k=0 run renders FT f(k*) view & FT k_x* diagnostics
      const ftBundle = resolveEigensolveBundle({
        activeSource: { kind: "saved-run", id: "run:cofeb-ft", runId: "cofeb-ft", label: "CoFeB" },
        activeDerivedDatasetId: null,
        registry,
        loader,
        sortBy: "wavevector",
        selectedModeId: "mode-1",
        allowClientStiffnessEstimate: false,
        material: DEFAULT_PERMALLOY_PARAMS,
        explicitModes: [
          {
            id: "mode-1",
            modeIndex: 1,
            label: "Mode 2",
            frequencyGHz: 1.02,
            eta: Number.NaN,
            veffRatio: Number.NaN,
            ipr: Number.NaN,
            ellipticityFactor: 1.2,
            alphaEff: 0.006,
            linewidthFwhmGHz: 0.03,
            qualityFactor: 34,
            lifetimeNs: 5.0,
            decayLengthUm: null,
            kVectorRadPerM: [0, 0, 0],
            fourierPeak: {
              modeIndex: 1,
              axisLabel: "k_x",
              axisUnit: [1, 0, 0],
              peakKRadPerUm: -29.5,
              peakKVectorRadPerM: [-29.5e6, 0, 0],
              peakIntensity: 1.0,
              secondaryPeakKRadPerUm: 29.5,
              isStandingMirrorPair: true,
            },
            discretization: "fem",
            hasSpatialVector: true,
          },
        ],
      });
      act(() => {
        root.render(
          <div>
            <EigenmodeSpectrumCard bundle={ftBundle} loader={loader} />
            <ModeThumbnailStrip
              modes={ftBundle.sortedModes}
              selectedModeId={ftBundle.selectedMode?.id ?? null}
            />
            <OverlapMatrixCard bundle={ftBundle} loader={loader} />
          </div>,
        );
      });
      const ftText = container.textContent ?? "";
      expect(ftText).toContain("k = 0 · FT k-proj");
      expect(ftText).toContain("FT f(k*)");
      expect(ftText).toContain("k_x* \u221229.5");
      expect(ftText).toContain("Wavevector k:");
      expect(ftText).toContain("FT k_x* = \u221229.5");
      expect(ftText).toContain("N/A (k = 0)");
    } finally {
      act(() => root.unmount());
      dom.restore();
    }
  });
});
