import { describe, expect, it, vi } from "vitest";

import { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import { EventBus } from "@/kernel/events/EventBus";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import { LayoutController } from "@/kernel/layout/LayoutController";

import { buildActiveStudySourceId, createAnalysisContextStore } from "./analysisContextStore";
import { createDerivedDatasetRegistry } from "./derivedDatasetRegistry";
import type {
  AnalysisSource,
  AnalyzeModuleManifest,
  AnalyzeModulePlugin,
} from "./analysisContextTypes";
import {
  createAnalysisSourceAdapterRegistry,
  deriveSupportedModules,
  getAnalysisSourceAdapterRegistryForApi,
} from "./analysisSourceAdapters";
import {
  CORE_ANALYZE_MODULE_MANIFESTS,
  createAnalyzeModuleRegistry,
} from "./analyzeModuleRegistry";
import {
  ANALYZE_VIEWPORT_MODULE_ID,
  createOpenAnalyzeForSourceCommand,
  OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
  openAnalyzeForSource,
  resolveDefaultModuleForSource,
  resolveStageAnalyzeTarget,
} from "./openAnalyzeForSource";

describe("openAnalyzeForSource, resolveStageAnalyzeTarget, adapters & module registry", () => {
  it("maps every study stage kind & config 1:1 to its canonical AnalyzeModuleId", () => {
    expect(
      resolveStageAnalyzeTarget("eigenmodes", { calculation_mode: "dispersion_modal" }),
    ).toEqual({ moduleId: "analysis.dispersion" });
    expect(resolveStageAnalyzeTarget("eigenmodes", {})).toEqual({
      moduleId: "analysis.eigensolve",
    });
    expect(
      resolveStageAnalyzeTarget("eigenmodes", { calculation_mode: "field_sweep" }),
    ).toEqual({ moduleId: "analysis.resonance" });
    expect(
      resolveStageAnalyzeTarget("frequency_response", { response_kind: "response_map" }),
    ).toEqual({ moduleId: "analysis.dispersion" });
    expect(
      resolveStageAnalyzeTarget("frequency_response", { response_kind: "fmr_response" }),
    ).toEqual({ moduleId: "analysis.resonance" });
    expect(resolveStageAnalyzeTarget("fft_response", { k_mode: "finite_k" })).toEqual({
      moduleId: "analysis.dispersion",
    });
    expect(resolveStageAnalyzeTarget("fft_response", { k_mode: "gamma" })).toEqual({
      moduleId: "analysis.resonance",
    });
    expect(resolveStageAnalyzeTarget("hysteresis")).toEqual({
      moduleId: "analysis.hysteresis",
    });
    expect(resolveStageAnalyzeTarget("run")).toEqual({
      moduleId: "analysis.postprocess",
    });
    expect(resolveStageAnalyzeTarget("antenna_field_solve")).toEqual({
      moduleId: "analysis.resonance",
      rightToolId: "antenna",
    });
    expect(resolveStageAnalyzeTarget("custom_stage")).toEqual({
      moduleId: "analysis.runs",
    });
  });

  it("executes analyze.openForSource atomically, infers moduleId from capabilities, switches main viewport to analysis-plots, and never touches Live split companion", async () => {
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    layout.setActiveViewportMainModule("viewport-3d");
    layout.setViewportCompanion({ moduleId: "field-map", placement: "beside" });
    layout.setActiveTab("study");

    const store = createAnalysisContextStore();
    const adapters = createAnalysisSourceAdapterRegistry({
      fetchRunDatasets: async () => ({
        items: [
          {
            dataset_id: "ds-disp-1",
            dataset_revision: "2",
            item_count: 16,
            manifest_resource_key: "res:disp",
            product_kind: "modal_eigen",
            run_id: "run-99",
            sample_count: 32,
            stage_id: "eigen_dispersion",
            status: {
              completeness: "complete",
              execution: "ready",
              qualification: "verified",
              resource: "ready",
            },
            title: "Dispersion 1D DE",
          },
        ],
        revision: "2",
        run_id: "run-99",
        schema_version: "1",
        status: "ready",
        total_count: 1,
      }),
    });

    const command = createOpenAnalyzeForSourceCommand({
      analysisContext: store,
      adapterRegistry: adapters,
      layout,
    });
    expect(command.id).toBe(OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID);

    const savedSource: AnalysisSource = {
      kind: "saved-run",
      id: "saved-run:run-99",
      runId: "run-99",
      folderPath: "/data/runs/run-99",
      label: "Run 99 (FEM)",
      discretization: "fem",
    };

    const result = await command.run({
      source: "explorer",
      layout,
      input: {
        source: savedSource,
        focus: { stageId: "eigen_dispersion", frequencyHz: 12.4e9 },
      },
    });

    expect(result.status).toBe("completed");
    expect(store.get().activeSource?.id).toBe("saved-run:run-99");
    expect(store.get().activeModuleId).toBe("analysis.dispersion");
    expect(store.get().focus?.stageId).toBe("eigen_dispersion");

    // Switches active viewport to analysis-plots WITHOUT mutating Live ribbon tab,
    // and cleanly suspends the Live split companion (Call A) so zero dual-split exists
    // while restoring it verbatim when returning to Live.
    expect(layout.get().activeViewportMainModuleId).toBe(ANALYZE_VIEWPORT_MODULE_ID);
    expect(layout.get().activeModuleTab).toBe("study");
    expect(layout.get().viewportCompanion).toBeNull();
    expect(layout.get().suspendedViewportCompanion).toEqual({
      moduleId: "field-map",
      placement: "beside",
    });

    // Returning to Live restores the suspended Live split companion intact
    layout.setActiveViewportMainModule("viewport-3d");
    expect(layout.get().viewportCompanion).toEqual({
      moduleId: "field-map",
      placement: "beside",
    });
    expect(layout.get().suspendedViewportCompanion).toBeNull();
  });

  it("pre-registers all 4 built-in source adapters and supports standalone-file & folder-batch capabilities", async () => {
    const adapters = createAnalysisSourceAdapterRegistry({
      inspectTrajectory: async (req) => ({
        format: "zarr_v3",
        path: req.path,
        selected_array: "m_t",
        arrays: [{ name: "m_t", shape: [128, 32, 32, 1, 3], chunks: [32, 32, 32, 1, 3], dtype: "float32", size_bytes: 4096 }],
        dt_s: 2e-12,
        uniform_sampling: true,
        nyquist_hz: 250e9,
        k_max_rad_per_m: Math.PI / 4e-9,
        cell_size_m: [4e-9, 4e-9, 5e-9],
        time_s_preview: [0, 2e-12],
        mean_m_preview: [[1, 1], [0, 0], [0, 0]],
      }),
    });

    expect(adapters.listKinds()).toEqual([
      "active-study",
      "saved-run",
      "folder-batch",
      "standalone-file",
    ]);

    const fileCaps = await adapters.inspectCapabilities({
      kind: "standalone-file",
      id: "standalone-file:/tmp/traj.zarr",
      path: "/tmp/traj.zarr",
      format: "zarr_v3",
      label: "traj.zarr",
    });
    expect(fileCaps.availableDatasets).toContain("time_trajectory");
    expect(fileCaps.supportedModules).toContain("analysis.postprocess");

    // ActiveStudySourceAdapter must NEVER assign foreign-run trajectories to active run-A
    const scopedAdapters = createAnalysisSourceAdapterRegistry({
      fetchRunDatasets: async () => ({
        items: [],
        revision: "1",
        run_id: "run-A",
        schema_version: "1",
        status: "ready",
        total_count: 0,
      }),
      listSessionTrajectories: async () => ({
        trajectories: [
          {
            path: "/project/run-A/traj.zarr",
            name: "traj.zarr",
            format: "zarr_v3",
            size_bytes: 1024,
            source: "project",
          },
          {
            path: "/project/run-B/traj.zarr",
            name: "traj.zarr",
            format: "zarr_v3",
            size_bytes: 1024,
            source: "project",
          },
        ],
      }),
    });
    const activeA = await scopedAdapters.listDatasets({
      kind: "active-study",
      id: "active-study:sess-1:run-A",
      sessionId: "sess-1",
      runId: "run-A",
      status: "running",
      label: "Run A",
    });
    expect(activeA.map((d) => d.provenance?.path)).toEqual(["/project/run-A/traj.zarr"]);

    // API-scoped registry routes active-study listDatasets through the workspace ControlRoomApi's
    // remote baseUrl, prefix, Bearer auth, and session B (never /sessions/current/).
    const observedUrls: string[] = [];
    const observedAuth: Array<string | null> = [];
    const remoteApi = new ControlRoomApi({
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
      authToken: "remote-adapter-tok",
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
        observedUrls.push(url);
        observedAuth.push(new Headers(init?.headers).get("authorization"));
        if (url.endsWith("/trajectories/list")) {
          return new Response(
            JSON.stringify({
              trajectories: [
                {
                  path: "/project/run-B/m_t.zarr",
                  name: "m_t.zarr",
                  format: "zarr_v3",
                  size_bytes: 512,
                  source: "session",
                  run_id: "run-B",
                  session_id: "B",
                },
              ],
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        return new Response(
          JSON.stringify({
            items: [],
            revision: "1",
            run_id: "run-B",
            schema_version: "1",
            status: "ready",
            total_count: 0,
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      },
    });

    const apiRegistry = getAnalysisSourceAdapterRegistryForApi(remoteApi);
    expect(getAnalysisSourceAdapterRegistryForApi(remoteApi)).toBe(apiRegistry);
    const activeB = await apiRegistry.listDatasets({
      kind: "active-study",
      id: "active-study:B:run-B",
      sessionId: "B",
      runId: "run-B",
      status: "ready",
      label: "Run B",
    });
    expect(activeB.map((d) => d.provenance?.path)).toEqual(["/project/run-B/m_t.zarr"]);
    expect(observedUrls).toEqual([
      "https://proxy.example/team/backend/v2/analysis/runs/run-B/datasets",
      "https://proxy.example/team/backend/v2/sessions/B/analysis/postprocessing/trajectories/list",
    ]);
    expect(observedAuth).toEqual(["Bearer remote-adapter-tok", "Bearer remote-adapter-tok"]);
  });

  it("pre-seeds 8 core lazy manifests and supports dynamic optional module registration, toggling, and lazy plugin loading", async () => {
    const registry = createAnalyzeModuleRegistry();
    expect(registry.listCoreManifests().map((m) => m.id)).toEqual([
      "analysis.runs",
      "analysis.dispersion",
      "analysis.resonance",
      "analysis.eigensolve",
      "analysis.hysteresis",
      "analysis.time-tables",
      "analysis.magnetic-textures",
      "analysis.postprocess",
    ]);
    expect(registry.listOptionalManifests()).toEqual([]);

    const fakePlugin = {
      id: "analysis.s21",
      label: "Transmission S21(f)",
    } as unknown as AnalyzeModulePlugin;
    const loader = vi.fn(async () => ({ default: fakePlugin }));
    const optionalManifest: AnalyzeModuleManifest = {
      id: "analysis.s21",
      label: "Transmission S21(f)",
      icon: registry.listCoreManifests()[0]!.icon,
      order: 70,
      core: false,
      acceptsSources: ["active-study", "saved-run"],
      acceptsDatasetKinds: ["fmr_spectrum"],
      supportsBatchFolder: false,
      spatialCapabilities: {
        supports2D: false,
        supports3D: false,
        supportsCompareAB: false,
        supportsRoiBrushing: false,
        defaultSplitMode: "solo",
      },
      load: loader,
    };

    const unregister = registry.registerManifest(optionalManifest);
    expect(registry.listOptionalManifests()).toHaveLength(1);
    // Disabled optional module is hidden from default listManifests() until toggled on
    expect(registry.listManifests().some((m) => m.id === "analysis.s21")).toBe(false);
    expect(registry.toggleOptionalModule("analysis.s21", true)).toBe(true);
    expect(registry.listManifests().some((m) => m.id === "analysis.s21")).toBe(true);

    // Lazy loader runs once and memoizes resolved plugin
    const loaded1 = await registry.loadPlugin("analysis.s21");
    const loaded2 = await registry.loadPlugin("analysis.s21");
    expect(loaded1).toBe(fakePlugin);
    expect(loaded2).toBe(fakePlugin);
    expect(loader).toHaveBeenCalledTimes(1);

    unregister();
    expect(registry.getManifest("analysis.s21")).toBeUndefined();
  });

  it("normalizes unscoped active-study IDs against deps.api and isolates per-kernel derivedDatasetRegistry in adapter lookup", async () => {
    const apiA = new ControlRoomApi({
      baseUrl: "https://node-a.example/api",
      sessionId: "sess-a",
      expectedApiInstance: null,
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
    });
    const apiB = new ControlRoomApi({
      baseUrl: "https://node-b.example/api",
      sessionId: "sess-b",
      expectedApiInstance: null,
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
    });
    const storeA = createAnalysisContextStore();
    const storeB = createAnalysisContextStore();

    const outcomeA = await openAnalyzeForSource(
      {
        source: {
          kind: "active-study",
          id: "active-study:current",
          sessionId: "current",
          runId: "current",
          status: "completed",
          label: "Active Study",
        },
        moduleId: "analysis.runs",
      },
      { api: apiA, analysisContext: storeA },
    );
    const outcomeB = await openAnalyzeForSource(
      {
        source: {
          kind: "active-study",
          id: "active-study:current",
          sessionId: "current",
          runId: "current",
          status: "completed",
          label: "Active Study",
        },
        moduleId: "analysis.runs",
      },
      { api: apiB, analysisContext: storeB },
    );

    expect(outcomeA.source.id).toBe(
      buildActiveStudySourceId({
        apiBaseUrl: "https://node-a.example/api",
        sessionId: "sess-a",
        runId: "current",
      }),
    );
    expect(outcomeB.source.id).toBe(
      buildActiveStudySourceId({
        apiBaseUrl: "https://node-b.example/api",
        sessionId: "sess-b",
        runId: "current",
      }),
    );
    expect(outcomeA.source.id).not.toBe(outcomeB.source.id);
    expect(storeA.get().activeSource?.id).toBe(outcomeA.source.id);
    expect(storeB.get().activeSource?.id).toBe(outcomeB.source.id);

    // Passing distinct DerivedDatasetRegistry instances returns distinct adapter registries.
    const derivedA = createDerivedDatasetRegistry();
    const derivedB = createDerivedDatasetRegistry();
    const adaptersA = getAnalysisSourceAdapterRegistryForApi(apiA, undefined, derivedA);
    const adaptersB = getAnalysisSourceAdapterRegistryForApi(apiA, undefined, derivedB);
    expect(adaptersA).not.toBe(adaptersB);
    expect(getAnalysisSourceAdapterRegistryForApi(apiA, undefined, derivedA)).toBe(adaptersA);
  });

  it("cancels delayed Open in Analyze Studio capability resolution after session reset or scope transition to A@2", async () => {
    const scopeA1 = "session=session-a&epoch=ep-a1&request_scope_epoch=inst-1%3A1";
    const scopeA2 = "session=session-a&epoch=ep-a2&request_scope_epoch=inst-1%3A2";

    let releaseCapabilities!: () => void;
    let markCapabilitiesEntered!: () => void;
    const capabilitiesGate = new Promise<void>((resolve) => {
      releaseCapabilities = resolve;
    });
    const capabilitiesEntered = new Promise<void>((resolve) => {
      markCapabilitiesEntered = resolve;
    });

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      sessionId: "session-a",
      expectedApiInstance: null,
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
    });
    api.setSessionScopeKey(scopeA1);

    const store = createAnalysisContextStore();
    const setActiveViewportMainModule = vi.fn();
    const onOpened = vi.fn();

    const delayedAdapters = createAnalysisSourceAdapterRegistry({
      fetchRunDatasets: async () => {
        markCapabilitiesEntered();
        await capabilitiesGate;
        return {
          items: [
            {
              dataset_id: "ds-fft",
              kind: "temporal_fft",
              label: "FFT",
              revision: "1",
            },
          ],
          revision: "1",
          run_id: "run-1",
          schema_version: "1",
          status: "ready",
          total_count: 1,
        } as never;
      },
      listSessionTrajectories: async () => ({ trajectories: [] }),
    });

    const sourceA1 = {
      kind: "active-study" as const,
      id: buildActiveStudySourceId({
        apiBaseUrl: api.getBaseUrl(),
        sessionId: "session-a",
        sessionScopeKey: scopeA1,
        runId: "run-1",
      }),
      sessionId: "session-a",
      runId: "run-1",
      status: "completed" as const,
      label: "Study A@1",
    };

    const delayedOpenPromise = openAnalyzeForSource(
      { source: sourceA1 },
      {
        api,
        analysisContext: store,
        adapterRegistry: delayedAdapters,
        layout: { setActiveViewportMainModule },
        onOpened,
      },
    );
    await capabilitiesEntered;

    // Live session transitions A@1 -> A@2 and resets analysisContext before capabilities return!
    api.setSessionScopeKey(scopeA2);
    store.reset();

    releaseCapabilities();
    const outcome = await delayedOpenPromise;

    expect(outcome.cancelled).toBe(true);
    expect(store.get().activeSource).toBeNull();
    expect(setActiveViewportMainModule).not.toHaveBeenCalled();
    expect(onOpened).not.toHaveBeenCalled();

    // Also verify RIBBON_RESULTS_OPEN_ANALYZE_COMMAND returns cancelled when delayed under A@1 -> A@2.
    const { RIBBON_COMMANDS, RIBBON_RESULTS_OPEN_ANALYZE_COMMAND } = await import(
      "@/modules/ribbon/ribbonCommands"
    );
    const openAnalyzeCmd = RIBBON_COMMANDS.find(
      (cmd) => cmd.id === RIBBON_RESULTS_OPEN_ANALYZE_COMMAND,
    )!;
    let releaseRibbonFetch!: () => void;
    let markRibbonFetchEntered!: () => void;
    const ribbonFetchGate = new Promise<void>((resolve) => {
      releaseRibbonFetch = resolve;
    });
    const ribbonFetchEntered = new Promise<void>((resolve) => {
      markRibbonFetchEntered = resolve;
    });
    const ribbonApi = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      sessionId: "session-a",
      expectedApiInstance: null,
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
      fetchImpl: async () => {
        markRibbonFetchEntered();
        await ribbonFetchGate;
        return new Response(
          JSON.stringify({ items: [], revision: "1", run_id: "current", schema_version: "1", status: "ready", total_count: 0 }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      },
    });
    ribbonApi.setSessionScopeKey(scopeA1);
    const ribbonStore = createAnalysisContextStore();
    const ribbonLayout = {
      get: () => ({ activeViewportMainModuleId: "viewport-3d" }),
      setActiveViewportMainModule: vi.fn(),
      setFocusedSlot: vi.fn(),
    };

    const ribbonPromise = Promise.resolve(
      openAnalyzeCmd.run({
        api: ribbonApi,
        analysisContext: ribbonStore,
        derivedDatasets: createDerivedDatasetRegistry(),
        layout: ribbonLayout,
        sessionScopeKey: scopeA1,
        source: "ribbon",
      } as never),
    );
    await ribbonFetchEntered;
    ribbonApi.setSessionScopeKey(scopeA2);
    ribbonStore.reset();
    releaseRibbonFetch();

    const ribbonResult = await ribbonPromise;
    expect(ribbonResult.status).toBe("cancelled");
    expect(ribbonStore.get().activeSource).toBeNull();
    expect(ribbonLayout.setActiveViewportMainModule).not.toHaveBeenCalled();
  });

  it("forwards parametricCubeDatasetId in openAnalyzeForSource and registers parametric_cube across manifests, adapters, and default-module routing", async () => {
    // 1. Core manifests advertise parametric_cube for runs, dispersion, and eigensolve
    const byId = new Map(CORE_ANALYZE_MODULE_MANIFESTS.map((m) => [m.id, m]));
    expect(byId.get("analysis.runs")?.acceptsDatasetKinds).toContain("parametric_cube");
    expect(byId.get("analysis.dispersion")?.acceptsDatasetKinds).toContain("parametric_cube");
    expect(byId.get("analysis.eigensolve")?.acceptsDatasetKinds).toContain("parametric_cube");

    // 2. deriveSupportedModules and resolveDefaultModuleForSource route parametric_cube cleanly
    const supported = deriveSupportedModules(["parametric_cube"], "saved-run", false);
    expect(supported).toContain("analysis.eigensolve");
    expect(supported).toContain("analysis.dispersion");

    const savedSource: AnalysisSource = {
      kind: "saved-run",
      id: "saved-run:run-param-7",
      runId: "run-param-7",
      folderPath: "/data/runs/run-param-7",
      label: "Parametric Sweep Run 7",
      discretization: "fdm",
    };
    expect(
      resolveDefaultModuleForSource(savedSource, {
        discretization: "fdm",
        availableDatasets: ["parametric_cube"],
        supportedModules: supported,
        supportsSpatial2D: true,
        supportsSpatial3D: true,
        supportsComparison: true,
        isPartial: false,
        hasMaterialParamsForAnalytic: false,
      }),
    ).toBe("analysis.eigensolve");

    // 3. openAnalyzeForSource forwards parametricCubeDatasetId into analysisContextStore
    const store = createAnalysisContextStore();
    const outcome = await openAnalyzeForSource(
      {
        source: savedSource,
        moduleId: "analysis.eigensolve",
        parametricCubeDatasetId: "ds_param_cube_77",
      },
      { analysisContext: store },
    );
    expect(outcome.cancelled).toBeUndefined();
    expect(outcome.moduleId).toBe("analysis.eigensolve");
    expect(store.get().parametricCubeDatasetId).toBe("ds_param_cube_77");
  });
});
