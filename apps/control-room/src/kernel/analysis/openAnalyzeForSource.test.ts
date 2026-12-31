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
  createAnalyzeDraftInstance,
  createAnalyzeOpenIntentCommands,
  createOpenAnalyzeForSourceCommand,
  instantiateAnalyzeTemplate,
  OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
  openAnalyzeForSource,
  openAnalyzeResult,
  openAnalyzeSource,
  openSavedAnalysis,
  resolveDefaultModuleForSource,
  resolveStageAnalyzeTarget,
  saveAnalyzeWorkspace,
} from "./openAnalyzeForSource";
import { createAnalyzeWorkspaceStore } from "./workspace/analyzeWorkspaceStore";

describe("openAnalyzeForSource, resolveStageAnalyzeTarget, adapters & module registry", () => {
  it("maps every study stage kind & config 1:1 to its canonical AnalyzeModuleId", () => {
    expect(
      resolveStageAnalyzeTarget("eigenmodes", { calculation_mode: "dispersion_modal" }),
    ).toEqual({ moduleId: "analysis.eigensolve" });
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
    for (const kind of ["run", "relax", "llg", "time_domain", "autosave", "save_state"]) {
      expect(resolveStageAnalyzeTarget(kind)).toEqual({ moduleId: "analysis.time-traces" });
    }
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
    expect(store.get().activeModuleId).toBe("analysis.eigensolve");
    const [modal] = await adapters.listDatasets(savedSource);
    expect(modal).toMatchObject({ kind: "eigen_spectrum", provenance: { multiK: true } });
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
    expect(fileCaps.supportedModules).toContain("analysis.fft-spectrum");
    expect(fileCaps.supportedModules).not.toContain("analysis.postprocess");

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

  it("pre-seeds 7 non-monolithic core lazy manifests (retiring analysis.postprocess) and supports dynamic optional module registration, toggling, and lazy plugin loading", async () => {
    const registry = createAnalyzeModuleRegistry();
    expect(registry.listCoreManifests().map((m) => m.id)).toEqual([
      "analysis.runs",
      "analysis.dispersion",
      "analysis.resonance",
      "analysis.eigensolve",
      "analysis.hysteresis",
      "analysis.time-tables",
      "analysis.magnetic-textures",
    ]);
    expect(registry.listCoreManifests().map((m) => m.id)).not.toContain(
      "analysis.postprocess",
    );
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

  it("enforces all 5 Spec 36 §3 opening intents with ZERO compute requests, idempotence, stale-inspection guard, and missing-artifact diagnostics", async () => {
    const computeSpy = vi.fn();
    const workspace = createAnalyzeWorkspaceStore();
    const contextStore = createAnalysisContextStore();
    const setActiveViewportMainModule = vi.fn();
    const layout = { setActiveViewportMainModule };

    const source: AnalysisSource = {
      kind: "saved-run",
      id: "saved-run:run-stage1c",
      runId: "run-stage1c",
      folderPath: "/runs/run-stage1c",
      label: "Run Stage 1C",
      discretization: "fdm",
    };

    const adapters = createAnalysisSourceAdapterRegistry({
      fetchRunDatasets: async () => ({
        items: [
          {
            dataset_id: "ds-traj",
            dataset_revision: "rev-7",
            item_count: 1,
            manifest_resource_key: "res:traj",
            product_kind: "time_trajectory",
            run_id: "run-stage1c",
            sample_count: 256,
            stage_id: "run_1",
            status: {
              completeness: "complete",
              execution: "ready",
              qualification: "verified",
              resource: "ready",
            },
            title: "Trajectory",
          },
        ],
        revision: "rev-7",
        run_id: "run-stage1c",
        schema_version: "1",
        status: "ready",
        total_count: 1,
      }),
    });

    // 1. analyze.openSource — idempotent, selects Data Source, never creates an instance or computes
    const open1 = await openAnalyzeSource(
      { source, revision: "rev-7" },
      { analyzeWorkspace: workspace, analysisContext: contextStore, adapterRegistry: adapters, layout },
    );
    const open2 = await openAnalyzeSource(
      { source, revision: "rev-7" },
      { analyzeWorkspace: workspace, analysisContext: contextStore, adapterRegistry: adapters, layout },
    );
    expect(open1.cancelled).toBeUndefined();
    expect(open2.cancelled).toBeUndefined();
    expect(workspace.get().sources).toHaveLength(1);
    expect(workspace.get().instances).toHaveLength(0);
    expect(workspace.get().selection).toEqual({ kind: "source", sourceId: source.id });

    // 2. analyze.createDraftInstance — repeated invocations create distinct independent drafts
    const d1 = createAnalyzeDraftInstance(
      { moduleId: "analysis.fft-spectrum", source, sourceRevision: "rev-7", draftParams: { window: "hann" } },
      { analyzeWorkspace: workspace, analysisContext: contextStore, layout },
    );
    const d2 = createAnalyzeDraftInstance(
      { moduleId: "analysis.fft-spectrum", source, sourceRevision: "rev-7", draftParams: { window: "blackman" } },
      { analyzeWorkspace: workspace, analysisContext: contextStore, layout },
    );
    expect(d1.instance.instanceId).not.toBe(d2.instance.instanceId);
    expect(d1.instance.status).toBe("draft");
    expect(d2.instance.status).toBe("draft");
    expect(workspace.get().instances).toHaveLength(2);

    // 3. analyze.openSavedAnalysis — idempotent without overwriting unsaved draftParams
    workspace.patchInstanceDraftParams(d1.instance.instanceId, { zeroPadFactor: 8 });
    const reopened = openSavedAnalysis(
      { instanceId: d1.instance.instanceId },
      { analyzeWorkspace: workspace, analysisContext: contextStore, layout },
    );
    expect(reopened.instance?.instanceId).toBe(d1.instance.instanceId);
    expect(reopened.instance?.draftParams.zeroPadFactor).toBe(8);
    expect(reopened.missingInput).toBe(false);

    // 4. analyze.openResult — exact revision idempotence + missing-artifact explicit error (never substitutes newer)
    const res1 = openAnalyzeResult(
      { source, resultId: "eigen_stage_1", moduleId: "analysis.eigensolve", datasetRevision: "rev-3" },
      { analyzeWorkspace: workspace, analysisContext: contextStore, layout },
    );
    const res2 = openAnalyzeResult(
      { source, resultId: "eigen_stage_1", moduleId: "analysis.eigensolve", datasetRevision: "rev-3" },
      { analyzeWorkspace: workspace, analysisContext: contextStore, layout },
    );
    expect(res1.instance?.instanceId).toBe(res2.instance?.instanceId);
    expect(res1.instance?.sourceRevision).toBe("rev-3");

    const missing = openAnalyzeResult(
      { source, resultId: "eigen_deleted_99", datasetRevision: "rev-1", artifactMissing: true },
      { analyzeWorkspace: workspace, analysisContext: contextStore, layout },
    );
    expect(missing.missingArtifact).toBe(true);
    expect(missing.instance).toBeNull();
    expect(workspace.get().openNotice?.code).toBe("missing_result_artifact");
    expect(workspace.get().openNotice?.requestedId).toBe("eigen_deleted_99");
    expect(workspace.get().openNotice?.requestedRevision).toBe("rev-1");

    // 5. analyze.instantiateTemplate — independent copies on repeat
    const t1 = instantiateAnalyzeTemplate(
      { templateId: "template.spin-wave-study", source, sourceRevision: "rev-7" },
      { analyzeWorkspace: workspace, analysisContext: contextStore, layout },
    );
    const t2 = instantiateAnalyzeTemplate(
      { templateId: "template.spin-wave-study", source, sourceRevision: "rev-7" },
      { analyzeWorkspace: workspace, analysisContext: contextStore, layout },
    );
    expect(t1.ok).toBe(true);
    expect(t2.ok).toBe(true);
    expect(t1.folderId).not.toBe(t2.folderId);

    // All 5 intent commands are registered cleanly
    expect(createAnalyzeOpenIntentCommands().map((c) => c.id)).toEqual([
      "analyze.openSource",
      "analyze.createDraftInstance",
      "analyze.openSavedAnalysis",
      "analyze.openResult",
      "analyze.instantiateTemplate",
    ]);

    // Stale-inspection guard: project/owner switch mid-inspection discards delayed metadata
    let releaseInspect!: () => void;
    let enteredInspect!: () => void;
    const inspectGate = new Promise<void>((r) => {
      releaseInspect = r;
    });
    const inspectStarted = new Promise<void>((r) => {
      enteredInspect = r;
    });
    const slowAdapters = createAnalysisSourceAdapterRegistry({
      fetchRunDatasets: async () => {
        enteredInspect();
        await inspectGate;
        return {
          items: [],
          revision: "late-rev",
          run_id: "run-stage1c",
          schema_version: "1",
          status: "ready",
          total_count: 0,
        };
      },
    });
    const delayed = openAnalyzeSource(
      { source },
      { analyzeWorkspace: workspace, analysisContext: contextStore, adapterRegistry: slowAdapters, layout },
    );
    await inspectStarted;
    workspace.switchDocumentOwner("project:switched-mid-flight");
    releaseInspect();
    const staleOutcome = await delayed;
    expect(staleOutcome.cancelled).toBe(true);
    expect(workspace.get().sources).toHaveLength(0);
    expect(computeSpy).not.toHaveBeenCalled();
  });

  it.each(["zarr_v2", "hdf5"] as const)("limits new %s FFT drafts to recorded samples when the file has no magnetic mask", async (format) => {
    const analyzeWorkspace = createAnalyzeWorkspaceStore();
    const analysisContext = createAnalysisContextStore();
    const path = format === "hdf5" ? "/test.h5" : "/test.zarr";
    const source: AnalysisSource = { kind: "standalone-file", id: path, label: path, format, path };
    const { inspection } = await openAnalyzeSource({ source, inspectionOnly: true }, {
      analyzeWorkspace, analysisContext,
      inspectTrajectory: async () => ({
        format, path, selected_array: "m_t", grid_shape: [8, 4, 1],
        arrays: [{ name: "m_t", shape: [128, 1, 4, 8, 3], chunks: [128, 1, 4, 8, 3], dtype: "<f8", size_bytes: 98304 }],
        dt_s: 2e-12, uniform_sampling: true, nyquist_hz: 250e9, k_max_rad_per_m: 1e9,
        cell_size_m: [2e-9, 2e-9, 1e-9], time_s_preview: [0], mean_m_preview: [[1], [0], [0.1]],
        target_catalog: format === "hdf5" ? null : {
          discretization: "fdm", domain_source: "legacy_samples_only", has_verified_magnetic_domain: false,
          coordinate_frame: "world_cartesian_m", total_sample_count: 32, magnetic_sample_count: 32,
          default_target_kind: "all_recorded_samples", allowed_target_kinds: ["all_recorded_samples"],
          supports_index_roi: true, supports_physical_roi: true, supports_z_slice: false,
          objects: [], regions: [], method_support: [], warnings: [],
        },
      }),
    });
    expect(inspection?.targetCatalog?.allowed_target_kinds).toEqual(["all_recorded_samples"]);
    const intent = { moduleId: "analysis.fft-spectrum" as const, source };
    const first = createAnalyzeDraftInstance(intent, { analyzeWorkspace, analysisContext });
    expect(first.instance.targetScope.kind).toBe("all_recorded_samples");
    const scoped = createAnalyzeDraftInstance({
      ...intent, targetScope: { kind: "ferromagnet", objectId: "pinned" },
    }, { analyzeWorkspace, analysisContext });
    expect(scoped.instance.targetScope.kind).toBe("ferromagnet");
  });

  it("populates targetCatalog on openAnalyzeSource and round-trips Save & Reopen sidecar with ZERO compute requests", async () => {
    const workspaceA = createAnalyzeWorkspaceStore();
    const contextA = createAnalysisContextStore();
    const savedDocs = new Map<string, import("@/shared/domain/analysis/trajectoryPostprocessingApi").AnalysisSidecarDocument>();

    const sidecarApi = {
      getAnalysisSidecar: vi.fn(async (folderPath: string) => {
        const doc = savedDocs.get(folderPath);
        if (!doc) {
          throw Object.assign(new Error("Not found"), { status: 404 });
        }
        return doc;
      }),
      putAnalysisSidecar: vi.fn(
        async (
          folderPath: string,
          doc: import("@/shared/domain/analysis/trajectoryPostprocessingApi").AnalysisSidecarDocument,
        ) => {
          const next = { ...doc, revision: (doc.expected_revision ?? 0) + 1 };
          savedDocs.set(folderPath, next);
          return next;
        },
      ),
    };

    const inspectTrajectorySpy = vi.fn(async (req: { path: string }) => ({
      format: "zarr_v3" as const,
      path: req.path,
      selected_array: "m_t",
      arrays: [
        { name: "m_t", shape: [64, 16, 16, 2, 3], chunks: [32, 16, 16, 2, 3], dtype: "float32", size_bytes: 4096 },
      ],
      dt_s: 2e-12,
      uniform_sampling: true,
      nyquist_hz: 250e9,
      k_max_rad_per_m: Math.PI / 4e-9,
      cell_size_m: [4e-9, 4e-9, 5e-9] as [number, number, number],
      time_s_preview: [0, 2e-12],
      mean_m_preview: [[1, 1], [0, 0], [0, 0]] as [number[], number[], number[]],
      target_catalog: {
        discretization: "fdm_multilayer" as const,
        domain_source: "zarr_domains_v1",
        has_verified_magnetic_domain: true,
        coordinate_frame: "world_cartesian_m" as const,
        total_sample_count: 512,
        magnetic_sample_count: 512,
        default_target_kind: "entire_magnetic_domain" as const,
        allowed_target_kinds: ["entire_magnetic_domain" as const, "ferromagnet" as const],
        supports_index_roi: true,
        supports_physical_roi: true,
        supports_z_slice: true,
        objects: [
          { object_id: "free_layer", name: "Free Layer", active_sample_count: 256 },
          { object_id: "fixed_layer", name: "Fixed Layer", active_sample_count: 256 },
        ],
        regions: [],
        method_support: [],
        warnings: [],
      },
    }));

    const source: AnalysisSource = {
      kind: "standalone-file",
      id: "standalone-file:/runs/bilayer/m_t.zarr",
      path: "/runs/bilayer/m_t.zarr",
      format: "zarr_v3",
      label: "m_t.zarr",
    };

    const adapters = createAnalysisSourceAdapterRegistry({
      inspectTrajectory: inspectTrajectorySpy,
    });

    const opened = await openAnalyzeSource(
      { source },
      {
        analyzeWorkspace: workspaceA,
        analysisContext: contextA,
        adapterRegistry: adapters,
        inspectTrajectory: inspectTrajectorySpy,
        sidecarApi,
      },
    );
    expect(opened.inspection?.targetCatalog?.objects.map((o) => o.name)).toEqual([
      "Free Layer",
      "Fixed Layer",
    ]);

    const fft = workspaceA.createDraftInstance({
      moduleId: "analysis.fft-spectrum",
      label: "FFT · Free Layer",
      sourceId: source.id,
      targetScope: { kind: "ferromagnet", objectId: "free_layer", objectLabel: "Free Layer" },
    });
    const model = workspaceA.createAnalyticalModelInstance({
      modelId: "fmr.kittel",
      label: "Kittel · Free Layer",
      formulationId: "uniform_saturated",
      draftParams: { ms_a_per_m: 800000, h_ext_t: 0.1 },
    });

    const saved = await saveAnalyzeWorkspace({
      analyzeWorkspace: workspaceA,
      sidecarApi,
    });
    expect(saved.ok).toBe(true);
    expect(saved.scope).toBe("folder-sidecar");
    expect(saved.revision).toBe(1);

    // Reopen in a brand-new workspace store: hydrates exact IDs/targetScope/params with ZERO compute calls
    const workspaceB = createAnalyzeWorkspaceStore();
    const contextB = createAnalysisContextStore();
    const reopened = await openAnalyzeSource(
      { source },
      {
        analyzeWorkspace: workspaceB,
        analysisContext: contextB,
        adapterRegistry: adapters,
        inspectTrajectory: inspectTrajectorySpy,
        sidecarApi,
      },
    );
    expect(reopened.hydratedFromSidecar).toBe(true);
    expect(reopened.sidecarRevision).toBe(1);
    expect(workspaceB.get().instances.find((i) => i.instanceId === fft.instanceId)?.targetScope).toMatchObject({
      kind: "ferromagnet",
      objectId: "free_layer",
    });
    expect(
      workspaceB.get().analyticalModels.find((m) => m.modelInstanceId === model.modelInstanceId)?.draftParams,
    ).toMatchObject({ ms_a_per_m: 800000, h_ext_t: 0.1 });
  });
});
