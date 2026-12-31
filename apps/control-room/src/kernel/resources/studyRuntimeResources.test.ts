import { readFileSync as readSourceFileSync } from "node:fs";

import { describe, expect, it, vi } from "vitest";

import {
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DISPERSION_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_FIELD_SWEEP_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_MODE_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_MODE_FIELD_META_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_SPECTRUM_V2_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_FMR_KITTEL_FIT_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_FMR_PEAKS_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_FMR_RESONANCE_FITS_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_MANIFEST_V1_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_MAGNETIC_SWEEP_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_CANCEL_REQUESTED_V1_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_PROGRESS_V1_PATH,
  ANALYSIS_FREQUENCY_RESPONSE_MAGNETIC_SWEEP_V1_PATH,
  ANALYSIS_HYSTERESIS_ADAPTIVE_REFINEMENT_PATH,
  ANALYSIS_HYSTERESIS_BOOKMARKS_PATH,
  ANALYSIS_HYSTERESIS_BRANCHES_PATH,
  ANALYSIS_HYSTERESIS_MINOR_LOOPS_PATH,
  ANALYSIS_HYSTERESIS_METRICS_PATH,
  ANALYSIS_HYSTERESIS_POINTS_PATH,
  ANALYSIS_HYSTERESIS_REVERSAL_FIELDS_PATH,
  ANALYSIS_HYSTERESIS_SATURATION_PATH,
  ANALYSIS_HYSTERESIS_STAGE_SETTLE_TRACE_PATH,
  ANALYSIS_HYSTERESIS_FAMILY_PATH,
  DATA_FIELD_META_PATH,
  DATA_TABLE_COLUMNS_PATH,
  DATA_TABLE_PATH,
  DIAGNOSTICS_SOLVER_PROFILE_PATH,
  MESHING_BUILDS_LATEST_SUCCESSFUL_PATH,
  MESHING_PERIODIC_PAIRS_PATH,
  MESHING_SUMMARY_PATH,
  MODEL_SCENE_PATH,
  MODEL_READINESS_PATH,
  PERSISTENCE_CHECKPOINTS_PATH,
  SIMULATION_RUN_CURRENT_PATH,
  SIMULATION_RUN_PATH,
  SIMULATION_STAGE_HYSTERESIS_EXECUTION_TREE_PATH,
  DATA_TABLE_ROWS_PATH,
  DATA_TABLES_PATH,
} from "../api/apiPaths";
import type {
  LiveStatusResource,
  StageExecutionResource,
} from "../api/apiTypes";
import { ControlRoomApiError } from "../api/ControlRoomApi";
import { activeLaneCapabilityFixture } from "./activeLaneCapabilityFixture.testSupport";
import { ResourceRuntimeStore } from "./ResourceRuntimeStore";

import {
  STUDY_RUNTIME_CONTROL_RESOURCE_KEYS,
  RUN_PERFORMANCE_RETRY_POLICY,
  hasPublishedFemMeshEvidence,
  isRunPerformanceObservationBusyError,
  readyCommandResourceData,
  completedResponseSweepRefresh,
  frequencyDomainJsonArtifactRevision,
  frequencyDomainManifestRevision,
  frequencyDomainSweepProgressRevision,
  frequencyDomainTextArtifactRevision,
  fieldMetaFreshnessRevision,
  ignoreMissingResource,
  resolveHysteresisExecutionTreeResourceKey,
  resolveFieldMetaResourceKey,
  runtimeCommandControlSessionStatusEquals,
  selectStudyRuntimeCommandSessionStatus,
  shouldLoadRuntimeCommandQueue,
  shouldLoadRuntimeCurrentRun,
  shouldLoadFrequencyDomainManifest,
  shouldLoadRuntimeMeshBuild,
  shouldLoadRuntimeMeshManifest,
  shouldLoadRuntimeMeshSummary,
  shouldLoadRuntimeScalars,
  shouldLoadSolverEnergyCurrent,
  solverEnergyCurrentDataForStatus,
  solverEnergyCurrentStatusForResource,
  solverEnergyCurrentStatusRevision,
  shouldLoadRuntimeStageExecution,
  shouldNotifyRunPerformanceResourceError,
  selectStageExecutionSessionIdentity,
  stageExecutionMatchesSessionIdentity,
  stageExecutionSessionIdentityEquals,
  studyRuntimeCommandSessionStatusEquals,
  tableRowsBinaryResourceKey,
} from "./studyRuntimeResources";

const capability = (status: string, reason = "test fixture") => ({ status, reason });

const frequencyDomainCapabilityFixture = {
  boundary: {
    floquet_modal: capability("semantic_only"),
    floquet_response: capability("unsupported"),
    periodic_pair_diagnostics: capability("reference_executable"),
    static_periodic: capability("partial_production_executable"),
  },
  demag: {
    floquet_dynamic_k: capability("unsupported"),
    static_periodic_pbc: capability("semantic_only"),
  },
  dispersion: {
    branch_tracking: capability("reference_executable"),
    k_path: capability("reference_executable"),
    production_cpu: capability("partial_production_executable"),
    production_cpu_gamma_k_path: capability("partial_production_executable"),
    production_gpu: capability("unsupported"),
    reference_cpu: capability("reference_executable"),
  },
  modal: {
    absorption_from_modes: capability("unsupported"),
    k_path: capability("reference_executable"),
    linewidths: capability("reference_executable"),
    mode_field_payload: capability("reference_executable"),
    mode_tracking: capability("reference_executable"),
    production_cpu: capability("unsupported"),
    production_gpu: capability("unsupported"),
    reference_cpu: capability("reference_executable"),
  },
  response: {
    frequency_sweep: capability("reference_executable"),
    magnetic_cpu: capability("partial_production_executable"),
    magnetic_gpu: capability("unsupported"),
    magnetoelastic_elastodynamic: capability("unsupported"),
    magnetoelastic_quasistatic: capability("unsupported"),
    mode_projected: capability("unsupported"),
  },
  schema_version: "frequency_domain_capabilities.v1",
  validation: {
    fmr_k0: capability("source_visible"),
  },
  visualization: {
    modal_dispersion_chart: capability("reference_executable"),
    modal_spectrum_chart: capability("reference_executable"),
    mode_3d_overlay: capability("reference_executable"),
    mode_table: capability("reference_executable"),
    response_field_3d_overlay: capability("reference_executable"),
    response_sweep_chart: capability("reference_executable"),
  },
} as const;

const FREQUENCY_DOMAIN_MANIFEST = {
  capabilities: frequencyDomainCapabilityFixture,
  eigen_namespace: "eigen",
  eigenmodes: {
    diagnostics_json: "{}",
    driven_response_available: false,
    dynamic_demag_k_available: false,
    floquet_modal_available: false,
    floquet_response_available: false,
    gpu_available: false,
    modal_solver_available: false,
    static_periodic_response_available: false,
    reason: "pending",
    status: "unavailable",
    study_kind: "eigenmodes",
  },
  existing_frequency_response_namespace_preserved: true,
  family_namespace: "frequencyDomain",
  floquet_nonzero_k_demag_supported: false,
  floquet_nonzero_k_response_supported: false,
  response: {
    diagnostics_json:
      '{"schema_version":"frequency_domain_availability.v1","execution_lane":"native_fem_mfem_frequency_domain_cpu","scope":"gamma_free_or_static_periodic_magnetic_response"}',
    driven_response_available: true,
    dynamic_demag_k_available: false,
    floquet_modal_available: false,
    floquet_response_available: false,
    gpu_available: false,
    modal_solver_available: false,
    static_periodic_response_available: true,
    reason: "",
    status: "ok",
    study_kind: "frequency_response",
  },
  response_cancel_requested: null,
  response_progress: null,
  result_manifest: null,
  schema_version: "frequency_domain_manifest.v1",
} as const;

const studyRuntimeResourcesUrl = new URL("./studyRuntimeResources.ts", import.meta.url);

// Source-contract assertions use "\n" fragments; normalize CRLF checkouts.
function readFileSync(url: URL, encoding: "utf8"): string {
  return readSourceFileSync(url, encoding).replace(/\r\n/g, "\n");
}

const baseResources: LiveStatusResource["resources"] = {
  artifact_revision: 0,
  artifacts_revision: 0,
  command_completion_revision: 0,
  commands_revision: 0,
  display_revision: 0,
  domain_generation_id: "1",
  engine_log_revision: 0,
  field_catalog_revision: 0,
  field_revision: 0,
  fields_revision: 0,
  mesh_build_revision: 0,
  mesh_revision: 0,
  mode_composition_revision: 0,
  region_coefficients_revision: 0,
  region_initial_state_revision: 0,
  region_membership_revision: 0,
  region_topology_revision: 0,
  scalars_revision: 0,
  scene_revision: 1,
  simulation_preparation_revision: 0,
  slice_revision: 0,
  solver_profile_revision: 0,
  stages_revision: 0,
  topology_revision: 0,
  visualization_state_revision: 0,
  workspace_revision: 0,
};

function statusWith({
  discretization = "fdm",
  explicitTopology = false,
  resources = {},
  run = null,
  sessionEpoch,
  sessionId = "session-1",
}: {
  discretization?: string;
  explicitTopology?: boolean;
  resources?: Partial<LiveStatusResource["resources"]>;
  run?: LiveStatusResource["run"];
  sessionEpoch?: string;
  sessionId?: string;
} = {}): LiveStatusResource {
  const activeLane = activeLaneCapabilityFixture();
  activeLane.authored = { ...activeLane.authored, discretization };
  activeLane.requested = { ...activeLane.requested, discretization };
  activeLane.resolved = {
    ...(activeLane.resolved ?? activeLane.requested),
    discretization,
  };
  return {
    api_contract_version: "2.0.0",
    runtime_bundle_version: "test-fixture",
    display: {
      active_quantity_id: "magnetization",
      auto_contrast: true,
      colormap: "viridis",
      field_component: "magnitude",
      max_points: 1000,
      slice_layer: 0,
      slice_mode: "xy",
      vector_density: 1,
      vector_glyphs: false,
      view_mode: "2d",
      x_chosen_size: 1,
      y_chosen_size: 1,
    },
    energies: {},
    lifecycle: {
      commandability: "allowed",
      connectivity: "connected",
      session_resource: "active",
      solver: "idle",
    },
    metrics: { total_steps: 0, uptime_seconds: 0 },
    solver: { state: "idle" },
    capabilities: {
      active_lane: activeLane,
      algorithms_available: [],
      binary_fields: true,
      cell_fields: true,
      eigen_modes: false,
      explicit_topology: explicitTopology,
      gpu_telemetry: true,
      node_fields: explicitTopology,
      preview_2d: true,
      preview_3d: true,
      scalar_history: true,
      structured_grid: !explicitTopology,
    },
    domain: {
      cell_count: 1,
      discretization,
      generation_id: "1",
    },
    resources: { ...baseResources, ...resources },
    run,
    session: {
      created_at: "2026-05-29T00:00:00.000Z",
      name: "Test session",
      session_epoch:
        sessionEpoch ?? `${sessionId}@2026-05-29T00:00:00.000Z`,
      request_scope_epoch: `test-api:${sessionId}`,
      session_id: sessionId,
      workspace_root: "/tmp/fullmag-test",
    },
  };
}

describe("study runtime command resource bundles", () => {
  it("loads model readiness into both production command resource bundles", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const fullBundle = source.slice(
      source.indexOf("export function useStudyRuntimeCommandResourceData"),
      source.indexOf("export function useRuntimeCommandControlResourceData"),
    );
    const controlBundle = source.slice(
      source.indexOf("export function useRuntimeCommandControlResourceData"),
      source.indexOf("export function useObjectMetricsResource"),
    );

    expect(fullBundle).toContain("useModelReadinessResource");
    expect(fullBundle).toContain("buildRuntimeCommandControlResourceData");
    expect(controlBundle).toContain("useModelReadinessResource");
    expect(controlBundle).toContain("buildRuntimeCommandControlResourceData");
    expect(STUDY_RUNTIME_CONTROL_RESOURCE_KEYS).toContain(MODEL_READINESS_PATH);
  });

  it("withholds a retained readiness snapshot while its production resource is stale", () => {
    const retained = {
      blockers: [],
      checks: [],
      ready_to_export: true,
      ready_to_run: true,
      scene_revision: 3,
    };

    expect(readyCommandResourceData(retained, "ready")).toBe(retained);
    expect(readyCommandResourceData(retained, "stale")).toBeNull();
    expect(readyCommandResourceData(retained, "loading")).toBeNull();
    expect(readyCommandResourceData(retained, "error")).toBeNull();
  });
  it("treats a missing frequency-domain artifact as missing while surfacing other failures", () => {
    expect(
      ignoreMissingResource<unknown>(
        new ControlRoomApiError("FMR peaks artifact is not available", 404),
      ),
    ).toBeNull();
    expect(() =>
      ignoreMissingResource<unknown>(
        new ControlRoomApiError("frequency-domain artifact failed", 500),
      ),
    ).toThrow("frequency-domain artifact failed");
  });

  it("suppresses notifications only for the run-performance observation busy conflict", () => {
    const busy = new ControlRoomApiError(
      "Performance observation is temporarily busy",
      409,
      null,
      "performance_observation_busy",
    );

    expect(isRunPerformanceObservationBusyError(busy)).toBe(true);
    expect(shouldNotifyRunPerformanceResourceError(busy)).toBe(false);
    expect(isRunPerformanceObservationBusyError(
      new ControlRoomApiError("Different conflict", 409, null, "other_conflict"),
    )).toBe(false);
    expect(shouldNotifyRunPerformanceResourceError(
      new ControlRoomApiError("Different conflict", 409, null, "other_conflict"),
    )).toBe(true);
    expect(shouldNotifyRunPerformanceResourceError(
      new ControlRoomApiError("Server failure", 500, null, "performance_observation_busy"),
    )).toBe(true);
  });

  it("measures the sampled solver trace at load and commit without polling", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const profileHook = source.slice(
      source.indexOf("export function useSolverProfileResource"),
      source.indexOf("export function useStudyRuntimeCommandResourceData"),
    );

    expect(profileHook).toContain("solverTraceObserver.observeProfileLoad");
    expect(profileHook).toContain("solverTraceObserver.observeProfileCommit");
    expect(profileHook).toContain("solverTraceObserver.mergeProfile");
    expect(profileHook).not.toContain("setInterval");
  });

  it("selects only command-control session status fields for always-mounted controls", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const controlHook = source.slice(
      source.indexOf("export function useRuntimeCommandControlResourceData"),
      source.indexOf("export function useObjectMetricsResource"),
    );

    expect(source).toContain("selectRuntimeCommandControlSessionStatus");
    expect(source).toContain("runtimeCommandControlSessionStatusEquals");
    expect(controlHook).toContain(
      "useSessionStatusSelector(selectRuntimeCommandControlSessionStatus",
    );
    expect(controlHook).not.toContain("useSessionStatus()");
  });

  it("builds scoped field metadata resource keys", () => {
    const expectedPath = DATA_FIELD_META_PATH.replace("{quantity_id}", "m");

    expect(
      resolveFieldMetaResourceKey("m", {
        component: "z",
        scope_id: "part:body",
        scope_kind: "part",
        snapshot_id: "hysteresis point 4",
        stage_id: "stage/1",
      }),
    ).toBe(
      `${expectedPath}?component=z&scope_id=part%3Abody&scope_kind=part&snapshot_id=hysteresis%20point%204&stage_id=stage%2F1`,
    );

    expect(
      resolveFieldMetaResourceKey("m", {
        component: "x",
        scope_id: "object:permalloy_layer",
        scope_kind: "object",
      }),
    ).toBe(
      `${expectedPath}?component=x&scope_id=permalloy_layer&scope_kind=object`,
    );
    expect(
      resolveFieldMetaResourceKey("m", {
        component: "magnitude",
        owner_object_id: "body-b",
        scope_id: "shared",
        scope_kind: "region",
      }),
    ).toBe(
      `${expectedPath}?component=magnitude&owner_object_id=body-b&scope_id=shared&scope_kind=region`,
    );
  });

  it("tracks field freshness independently of the payload revision", () => {
    const base = {
      components: 3,
      domain_generation_id: "8",
      field_revision: 12,
      kind: "vector_field",
      label: "Demagnetizing field",
      location: "magnetic_only",
      materialization_wall_time_ns: 80_000_000,
      materialized_at_unix_ms: 1_700_000_000_000,
      observation_frame: { observation_frame_id: "obs-frame-40" },
      quantity_id: "H_demag",
      source_revision: 7,
      source_step: 40,
      stale_by_steps: 10,
      state: "stale_complete",
      stats: null,
      unit: "A/m",
    } as const;

    expect(fieldMetaFreshnessRevision(base as never)).toBe(
      "obs-frame-40:12:stale_complete:7:40:10:1700000000000:80000000:",
    );
    expect(
      fieldMetaFreshnessRevision({
        ...base,
        source_step: 50,
        stale_by_steps: 0,
        state: "complete",
      } as never),
    ).not.toBe(fieldMetaFreshnessRevision(base as never));
    expect(
      fieldMetaFreshnessRevision({
        ...base,
        observation_frame: { observation_frame_id: "obs-frame-41" },
      } as never),
    ).not.toBe(fieldMetaFreshnessRevision(base as never));
    expect(
      fieldMetaFreshnessRevision({
        ...base,
        materialization_error: "native preview snapshot failed",
        state: "error",
      } as never),
    ).toBe(
      "obs-frame-40:12:error:7:40:10:1700000000000:80000000:native preview snapshot failed",
    );
  });

  it("builds hysteresis execution tree resource keys with include flags", () => {
    const expectedPath = SIMULATION_STAGE_HYSTERESIS_EXECUTION_TREE_PATH.replace(
      "{stage_id}",
      "stage%201",
    );

    expect(
      resolveHysteresisExecutionTreeResourceKey("stage 1", {
        after: 3,
        before: 2,
        include_bookmarks: true,
        include_snapshots: false,
        include_warnings: true,
        window: "active",
      }),
    ).toBe(
      `${expectedPath}?after=3&before=2&include_bookmarks=true&include_snapshots=false&include_warnings=true&window=active`,
    );
  });

  it("treats session identity changes as runtime command control changes", () => {
    const previous = statusWith({
      resources: { commands_revision: 2, scene_revision: 8 },
      sessionId: "session-old",
    }) as LiveStatusResource;
    const next = statusWith({
      resources: { commands_revision: 2, scene_revision: 8 },
      sessionId: "session-new",
    }) as LiveStatusResource;

    expect(runtimeCommandControlSessionStatusEquals(previous, next)).toBe(false);
  });

  it("treats resolved lane changes as runtime command control changes with stale DomainMeta", () => {
    const previous = statusWith({ discretization: "fdm" }) as LiveStatusResource;
    const next = statusWith({ discretization: "fdm" }) as LiveStatusResource;
    next.capabilities.active_lane = {
      ...next.capabilities.active_lane,
      resolved: {
        ...next.capabilities.active_lane.requested,
        discretization: "fem",
      },
    };
    next.domain.discretization = "fdm";

    expect(runtimeCommandControlSessionStatusEquals(previous, next)).toBe(false);
  });

  it("treats a new epoch of the same session id as a runtime command control change", () => {
    const previous = statusWith({ sessionEpoch: "session-1@1000" }) as LiveStatusResource;
    const next = statusWith({ sessionEpoch: "session-1@2000" }) as LiveStatusResource;

    expect(runtimeCommandControlSessionStatusEquals(previous, next)).toBe(false);
  });

  it("treats run identity changes as runtime command control changes", () => {
    const previous = statusWith({
      resources: { commands_revision: 2, scene_revision: 8 },
      run: {
        requested_device: "auto",
        resolved_device: "gpu",
        run_id: "run-old",
        selection_reason: "availability_first_gpu_no_qualified_profile",
        solver_steps: 0,
        solver_time: 0,
        stage_count: 1,
        stage_index: 0,
        stage_label: "relax",
        started_at: "0",
      },
    }) as LiveStatusResource;
    const next = statusWith({
      resources: { commands_revision: 2, scene_revision: 8 },
      run: {
        requested_device: "auto",
        resolved_device: "gpu",
        run_id: "run-new",
        selection_reason: "availability_first_gpu_no_qualified_profile",
        solver_steps: 0,
        solver_time: 0,
        stage_count: 1,
        stage_index: 0,
        stage_label: "relax",
        started_at: "0",
      },
    }) as LiveStatusResource;

    expect(runtimeCommandControlSessionStatusEquals(previous, next)).toBe(false);
  });

  it("treats command completion revision changes as runtime command control changes", () => {
    const previous = statusWith({
      resources: {
        command_completion_revision: 3,
        commands_revision: 4,
        stages_revision: 2,
      },
    }) as LiveStatusResource;
    const next = statusWith({
      resources: {
        command_completion_revision: 4,
        commands_revision: 4,
        stages_revision: 2,
      },
    }) as LiveStatusResource;

    expect(runtimeCommandControlSessionStatusEquals(previous, next)).toBe(false);
  });

  it("selects only command-palette session status fields for the full runtime command bundle", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const commandBundleHook = source.slice(
      source.indexOf("export function useStudyRuntimeCommandResourceData"),
      source.indexOf("export function useRuntimeCommandControlResourceData"),
    );

    expect(source).toContain("selectStudyRuntimeCommandSessionStatus");
    expect(source).toContain("studyRuntimeCommandSessionStatusEquals");
    expect(commandBundleHook).toMatch(
      /useSessionStatusSelector\(\s*selectStudyRuntimeCommandSessionStatus/,
    );
    expect(commandBundleHook).not.toContain("useSessionStatus()");
    expect(commandBundleHook).not.toContain("sessionStatus.data");
  });

  it("treats command completion revision changes as full runtime command state changes", () => {
    const previous = selectStudyRuntimeCommandSessionStatus({
      data: statusWith({
        resources: {
          command_completion_revision: 3,
          commands_revision: 4,
          stages_revision: 2,
        },
      }) as LiveStatusResource,
    });
    const next = selectStudyRuntimeCommandSessionStatus({
      data: statusWith({
        resources: {
          command_completion_revision: 4,
          commands_revision: 4,
          stages_revision: 2,
        },
      }) as LiveStatusResource,
    });

    expect(studyRuntimeCommandSessionStatusEquals(previous, next)).toBe(false);
  });

  it.each([
    "region_topology_revision",
    "region_membership_revision",
    "region_coefficients_revision",
    "region_initial_state_revision",
  ] as const)("publishes %s changes to both runtime command selectors", (key) => {
    const previous = statusWith({ resources: { [key]: 3 } }) as LiveStatusResource;
    const next = statusWith({ resources: { [key]: 4 } }) as LiveStatusResource;
    const previousStudy = selectStudyRuntimeCommandSessionStatus({ data: previous });
    const nextStudy = selectStudyRuntimeCommandSessionStatus({ data: next });

    expect(nextStudy?.resources[key]).toBe(4);
    expect(studyRuntimeCommandSessionStatusEquals(previousStudy, nextStudy)).toBe(false);
    expect(runtimeCommandControlSessionStatusEquals(previous, next)).toBe(false);
  });

  it("treats domain generation changes as full runtime command state changes", () => {
    const previous = selectStudyRuntimeCommandSessionStatus({
      data: statusWith({
        discretization: "fem",
        resources: {
          domain_generation_id: "0",
          mesh_revision: 0,
        },
      }) as LiveStatusResource,
    });
    const next = selectStudyRuntimeCommandSessionStatus({
      data: statusWith({
        discretization: "fem",
        resources: {
          domain_generation_id: "5",
          mesh_revision: 0,
        },
      }) as LiveStatusResource,
    });

    expect(studyRuntimeCommandSessionStatusEquals(previous, next)).toBe(false);
  });

  it("keeps always-mounted command controls off the full runtime resource bundle", () => {
    expect(STUDY_RUNTIME_CONTROL_RESOURCE_KEYS).not.toEqual(
      expect.arrayContaining([
        DIAGNOSTICS_SOLVER_PROFILE_PATH,
        MESHING_BUILDS_LATEST_SUCCESSFUL_PATH,
        MESHING_SUMMARY_PATH,
        MODEL_SCENE_PATH,
        PERSISTENCE_CHECKPOINTS_PATH,
        SIMULATION_RUN_CURRENT_PATH,
      ]),
    );
  });

  it("loads an explicitly selected result context by run id", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const hookSource = source.slice(
      source.indexOf("export function useResultContextRunResource"),
      source.indexOf("export function useStageExecutionResource"),
    );

    expect(SIMULATION_RUN_PATH).toBeTruthy();
    expect(hookSource).toMatch(/api\.simulation\s*\.run\(runId/);
    expect(hookSource).toContain("resourceKey");
  });

  it("scopes simulation and checkpoint resources to the active session", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const simulationHooks = source.slice(
      source.indexOf("export function useCommandQueueResource"),
      source.indexOf("export function useArtifactsResource"),
    );
    const checkpointHooks = source.slice(
      source.indexOf("export function useCheckpointCatalogResource"),
      source.indexOf("export function useEngineLogResource"),
    );

    expect(source).toContain(
      'import { useSessionScopedResourceKey } from "./useSessionScopedResourceKey"',
    );
    expect(simulationHooks).toContain(
      "useSessionScopedResourceKey(\n    SIMULATION_COMMANDS_PATH",
    );
    expect(simulationHooks).toContain(
      "enabled: Boolean(commandId) && sessionIdentity !== null",
    );
    expect(simulationHooks).toContain(
      "enabled: enabled && Boolean(runId) && sessionIdentity !== null",
    );
    expect(checkpointHooks).toContain(
      "useSessionScopedResourceKey(\n    PERSISTENCE_CHECKPOINTS_PATH",
    );
    expect(checkpointHooks).toContain(
      "enabled: Boolean(checkpointId) && sessionIdentity !== null",
    );
  });

  it("scopes field, scalar and table data resources to the active session", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const dataHooks = source.slice(
      source.indexOf("export function useArtifactsResource"),
      source.indexOf("export function useCheckpointCatalogResource"),
    );

    expect(dataHooks).toContain("useSessionScopedResourceKey");
    expect(dataHooks).toContain("unscopedResourceKey");
    expect(dataHooks).toContain("enabled: enabled && sessionIdentity !== null");
    expect(source).toContain("tableRowsBinaryResourceKey(");
    expect(dataHooks).toContain("DATA_FIELDS_PATH");
    // Row hooks derive their unscoped key through the shared helper, which
    // is the single place that expands DATA_TABLE_ROWS_PATH.
    expect(dataHooks).toContain("tableRowsResourceKey(");
    expect(source).toContain(
      "DATA_TABLE_ROWS_PATH.replace(\"{table_id}\", tableId)",
    );
  });

  it("uses one session-scoped wrapper for analysis and diagnostics families", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const analysisHooks = source.slice(
      source.indexOf("export function useHysteresisPointsResource"),
      source.indexOf("export function useFieldCatalogResource"),
    );
    const diagnosticsHooks = source.slice(
      source.indexOf("export function useEngineLogResource"),
      source.indexOf("export function useModelReadinessResource"),
    );

    expect(source).toContain("function useSessionScopedResource<TData>");
    expect(source).toContain(
      "enabled: enabled && sessionIdentity !== null",
    );
    expect(analysisHooks).toContain("useSessionScopedResource<");
    expect(diagnosticsHooks).toContain("useSessionScopedResource<");
    expect(diagnosticsHooks).toContain(
      "resourceKey: DIAGNOSTICS_ENGINE_LOG_PATH",
    );
    expect(diagnosticsHooks).toContain(
      "resourceKey: DIAGNOSTICS_SOLVER_PROFILE_PATH",
    );
  });

  it("exposes the magnetic response sweep artifact as an optional runtime resource", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const hookSource = source.slice(
      source.indexOf("export function useMagneticResponseSweepResource"),
      source.indexOf("export function useStudyRuntimeCommandResourceData"),
    );

    expect(ANALYSIS_FREQUENCY_RESPONSE_MAGNETIC_SWEEP_V1_PATH).toBeTruthy();
    expect(hookSource).toMatch(/api\.analysis\.frequencyResponse\s*\.magneticSweepV1/);
    expect(hookSource).toContain("ignoreMissingResource<MagneticResponseSweepResource>");
    expect(hookSource).toContain(
      "resourceKey: ANALYSIS_FREQUENCY_RESPONSE_MAGNETIC_SWEEP_V1_PATH",
    );
  });

  it("keeps CPU and GPU telemetry global to the host", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const gpuHook = source.slice(
      source.indexOf("export function useGpuTelemetryResource"),
      source.indexOf("export function useCpuTelemetryResource"),
    );
    const cpuHook = source.slice(
      source.indexOf("export function useCpuTelemetryResource"),
      source.indexOf("export function useSolverProfileResource"),
    );

    expect(gpuHook).toContain("return useResource<GpuTelemetryResource>");
    expect(cpuHook).toContain("return useResource<CpuTelemetryResource>");
    expect(gpuHook).not.toContain("useSessionScopedResource");
    expect(cpuHook).not.toContain("useSessionScopedResource");
  });

  it("exposes the frequency-domain family manifest as a revision-gated analysis resource", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const hookSource = source.slice(
      source.indexOf("export function useFrequencyDomainManifestResource"),
      source.indexOf("export function useHysteresisPointsResource"),
    );

    expect(ANALYSIS_FREQUENCY_DOMAIN_MANIFEST_V1_PATH).toBeTruthy();
    expect(hookSource).toMatch(/api\.analysis\.frequencyDomain\s*\.manifestV1/);
    expect(hookSource).toContain(
      "ignoreMissingResource<FrequencyDomainManifestResource>",
    );
    expect(hookSource).toContain(
      "resourceKey: ANALYSIS_FREQUENCY_DOMAIN_MANIFEST_V1_PATH",
    );
    expect(shouldLoadFrequencyDomainManifest(true, statusWith())).toBe(false);
    expect(
      shouldLoadFrequencyDomainManifest(
        true,
        statusWith({ resources: { artifact_revision: 2 } }),
      ),
    ).toBe(true);
    expect(
      shouldLoadFrequencyDomainManifest(
        true,
        statusWith({ resources: { artifacts_revision: 3 } }),
      ),
    ).toBe(true);
    expect(
      shouldLoadFrequencyDomainManifest(
        true,
        statusWith({ resources: { stages_revision: 4 } }),
      ),
    ).toBe(true);
  });

  it("revises identical frequency-domain bytes when artifact ownership changes", () => {
    const base = {
      schema_version: "frequency_domain_text_artifact.v1", status: "ready",
      artifact_path: "eigen/dispersion.csv", resource_key: ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DISPERSION_PATH,
      content_type: "text/csv; charset=utf-8", text: "sample_index,frequency_hz\n0,1e9\n",
      missing_reason: null, session_id: "session-a", run_id: "run-a", stage_id: "stage-a",
      mesh_generation_id: "mesh-a", artifact_set_id: "set-a", revision: "same-revision", content_digest: "same-digest",
    };
    const textRevision = frequencyDomainTextArtifactRevision(base);
    const jsonRevision = frequencyDomainJsonArtifactRevision(base);
    for (const key of ["session_id", "run_id", "stage_id", "mesh_generation_id", "artifact_set_id"] as const) {
      expect(frequencyDomainTextArtifactRevision({ ...base, [key]: "other" })).not.toBe(textRevision);
      expect(frequencyDomainJsonArtifactRevision({ ...base, [key]: "other" })).not.toBe(jsonRevision);
    }
    expect(frequencyDomainTextArtifactRevision({ ...base, revision: "new-revision" })).not.toBe(textRevision);
    expect(frequencyDomainTextArtifactRevision({ ...base, content_digest: "new-digest" })).not.toBe(textRevision);
    expect(frequencyDomainTextArtifactRevision({ ...base, session_id: "a|b", run_id: "c" })).not.toBe(
      frequencyDomainTextArtifactRevision({ ...base, session_id: "a", run_id: "b|c" }),
    );
    expect(frequencyDomainJsonArtifactRevision({ ...base, session_id: "a:b", run_id: "c" })).not.toBe(
      frequencyDomainJsonArtifactRevision({ ...base, session_id: "a", run_id: "b:c" }),
    );
  });

  it("revises frequency-domain artifacts when generation membership changes and distinguishes legacy omission", () => {
    const base = {
      schema_version: "frequency_domain_text_artifact.v1",
      status: "ready",
      artifact_path: "eigen/dispersion.csv",
      resource_key: ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DISPERSION_PATH,
      content_type: "text/csv; charset=utf-8",
      text: "sample_index,frequency_hz\n0,1e9\n",
      missing_reason: null,
      session_id: "session-a",
      run_id: "run-a",
      stage_id: "stage-a",
      mesh_generation_id: "mesh-a",
      artifact_set_id: "same-artifact-folder",
      revision: "same-revision",
      content_digest: "same-payload-hash",
    };
    const generationA = {
      ...base,
      generation_id: "generation-a",
      generation_status: "member_verified_owner_bound" as const,
    };
    const generationB = { ...generationA, generation_id: "generation-b" };

    expect(frequencyDomainTextArtifactRevision(generationB)).not.toBe(
      frequencyDomainTextArtifactRevision(generationA),
    );
    expect(frequencyDomainJsonArtifactRevision(generationB)).not.toBe(
      frequencyDomainJsonArtifactRevision(generationA),
    );
    expect(
      frequencyDomainTextArtifactRevision({
        ...generationA,
        generation_status: "member_verified_unbound",
      }),
    ).not.toBe(frequencyDomainTextArtifactRevision(generationA));

    const missingGenerationStatus = {
      ...base,
      generation_id: undefined,
      generation_status: undefined,
    };
    const explicitlyLegacy = {
      ...base,
      generation_id: undefined,
      generation_status: "legacy_unverified" as const,
    };
    expect(frequencyDomainTextArtifactRevision(missingGenerationStatus)).not.toBe(
      frequencyDomainTextArtifactRevision(explicitlyLegacy),
    );
    expect(frequencyDomainJsonArtifactRevision(missingGenerationStatus)).not.toBe(
      frequencyDomainJsonArtifactRevision(explicitlyLegacy),
    );
  });

  it("changes frequency-domain text artifact revision when dispersion CSV contents change", () => {
    const baseArtifact = {
      artifact_path: "eigen/dispersion.csv",
      content_type: "text/csv; charset=utf-8",
      missing_reason: null,
      path_metadata: {
        sampling: {
          closed: false,
          kind: "path",
          points: [
            { k_vector: [0, 0, 0], label: "G" },
            { k_vector: [1, 0, 0], label: "X" },
          ],
          samples_per_segment: [1],
        },
      },
      resource_key: ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DISPERSION_PATH,
      schema_version: "frequency_domain_text_artifact.v1",
      status: "ready",
      text: "sample_index,path_s_rad_per_m,frequency_hz\n0,0,1400000000\n",
    };
    const baseRevision = frequencyDomainTextArtifactRevision(baseArtifact);

    expect(
      frequencyDomainTextArtifactRevision({
        ...baseArtifact,
        text: "sample_index,path_s_rad_per_m,frequency_hz\n0,0,1780000000\n",
      }),
    ).not.toBe(baseRevision);
    expect(
      frequencyDomainTextArtifactRevision({
        ...baseArtifact,
        path_metadata: {
          sampling: {
            closed: false,
            kind: "path",
            points: [
              { k_vector: [0, 0, 0], label: "G" },
              { k_vector: [2, 0, 0], label: "M" },
            ],
            samples_per_segment: [1],
          },
        },
      }),
    ).not.toBe(baseRevision);
  });

  it("exposes modal dispersion as a canonical text artifact resource", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const hookSource = source.slice(
      source.indexOf("export function useFrequencyDomainEigenDispersionResource"),
      source.indexOf("export function useFrequencyDomainEigenModeResource"),
    );

    expect(ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DISPERSION_PATH).toBeTruthy();
    expect(hookSource).toMatch(/api\.analysis\.frequencyDomain\s*\.eigenDispersion/);
    expect(hookSource).toContain(
      "resolveRevision: frequencyDomainTextArtifactRevision",
    );
    expect(hookSource).toContain(
      "resourceKey: ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DISPERSION_PATH",
    );
  });

  it("exposes mesh periodic pairs as a revision-gated meshing resource", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const hookSource = source.slice(
      source.indexOf("export function useMeshPeriodicPairsResource"),
      source.indexOf("export function useHysteresisStagePlanResource"),
    );

    expect(MESHING_PERIODIC_PAIRS_PATH).toBeTruthy();
    expect(hookSource).toMatch(/api\.meshing\s*\.periodicPairs/);
    expect(hookSource).toContain(
      "ignoreMissingResource<MeshPeriodicPairsResource>",
    );
    expect(hookSource).toContain(
      "useSessionScopedResourceKey(\n    MESHING_PERIODIC_PAIRS_PATH",
    );
    expect(hookSource).toContain("resourceKey,");
    expect(hookSource).toContain(
      "resolveRevision: (data) => data?.revision ?? null",
    );
  });

  it("changes the frequency-domain manifest revision when artifact state changes", () => {
    const baseRevision = frequencyDomainManifestRevision(
      FREQUENCY_DOMAIN_MANIFEST,
    );
    const progressRevision = frequencyDomainManifestRevision({
      ...FREQUENCY_DOMAIN_MANIFEST,
      response_progress: {
        complete: false,
        completed_frequency_points: 1,
        current_frequency_hz: 1.0e9,
        latest_artifact_manifest_path: "response/artifact_manifest.json",
        missing_reason: null,
        partial_artifacts_available: true,
        progress_json:
          '{"schema_version":"frequency_domain_sweep_progress.v1","state":"running"}',
        schema_version: "frequency_domain_sweep_progress.v1",
        state: "running",
        status: "ready",
        total_frequency_points: 4,
        written_frequency_point_artifacts: 1,
      },
    });
    const cancelRevision = frequencyDomainManifestRevision({
      ...FREQUENCY_DOMAIN_MANIFEST,
      response_cancel_requested: {
        complete: false,
        completed_frequency_points: 1,
        current_frequency_hz: 1.0e9,
        latest_artifact_manifest_path: "response/artifact_manifest.json",
        missing_reason: null,
        partial_artifacts_available: true,
        progress_json:
          '{"schema_version":"frequency_domain_sweep_progress.v1","state":"cancel_requested"}',
        schema_version: "frequency_domain_sweep_progress.v1",
        state: "cancel_requested",
        status: "cancel_requested",
        total_frequency_points: 4,
        written_frequency_point_artifacts: 1,
      },
    });
    const resultRevision = frequencyDomainManifestRevision({
      ...FREQUENCY_DOMAIN_MANIFEST,
      result_manifest: {
        artifact_path: "frequency_domain/manifest.v1.json",
        missing_reason: null,
        payload: { schema_version: "frequency_domain_manifest.v1" },
        resource_key: ANALYSIS_FREQUENCY_DOMAIN_MANIFEST_V1_PATH,
        schema_version: "frequency_domain_manifest.v1",
        status: "ready",
      },
    });

    expect(progressRevision).not.toBe(baseRevision);
    expect(cancelRevision).not.toBe(baseRevision);
    expect(resultRevision).not.toBe(baseRevision);
  });

  it("changes frequency-domain progress revision for partial artifact state", () => {
    const baseProgress = {
      complete: false,
      completed_frequency_points: 1,
      current_frequency_hz: 1.0e9,
      demag_mode: "periodic_airbox_k0",
      frequency_max_hz: 4.0e9,
      frequency_min_hz: 1.0e9,
      latest_artifact_manifest_path: "frequency_domain/manifest.v1.json",
      missing_reason: null,
      partial_artifacts_available: true,
      progress_json:
        '{"schema_version":"frequency_domain_sweep_progress.v1","state":"interrupted"}',
      schema_version: "frequency_domain_sweep_progress.v1",
      state: "interrupted",
      status: "interrupted",
      total_frequency_points: 4,
      written_frequency_point_artifacts: 1,
    };
    const baseRevision = frequencyDomainSweepProgressRevision(baseProgress);

    expect(
      frequencyDomainSweepProgressRevision({ ...baseProgress, state: "cancelled" }),
    ).not.toBe(baseRevision);
    expect(
      frequencyDomainSweepProgressRevision({
        ...baseProgress,
        written_frequency_point_artifacts: 2,
      }),
    ).not.toBe(baseRevision);
    expect(
      frequencyDomainSweepProgressRevision({
        ...baseProgress,
        partial_artifacts_available: false,
      }),
    ).not.toBe(baseRevision);
    expect(
      frequencyDomainSweepProgressRevision({
        ...baseProgress,
        latest_artifact_manifest_path: "frequency_domain/manifest.partial.v1.json",
      }),
    ).not.toBe(baseRevision);
    expect(
      frequencyDomainSweepProgressRevision({
        ...baseProgress,
        current_frequency_hz: 1.5e9,
      }),
    ).not.toBe(baseRevision);
    expect(
      frequencyDomainSweepProgressRevision({
        ...baseProgress,
        frequency_min_hz: 1.25e9,
      }),
    ).not.toBe(baseRevision);
    expect(
      frequencyDomainSweepProgressRevision({
        ...baseProgress,
        frequency_max_hz: 5.0e9,
      }),
    ).not.toBe(baseRevision);
    expect(
      frequencyDomainSweepProgressRevision({
        ...baseProgress,
        demag_mode: "enabled",
      }),
    ).not.toBe(baseRevision);
    expect(
      frequencyDomainSweepProgressRevision({
        ...baseProgress,
        progress_json:
          '{"schema_version":"frequency_domain_sweep_progress.v1","state":"running","native_iteration_count":64,"native_relative_residual_l2_norm":0.0075}',
      }),
    ).not.toBe(baseRevision);
  });

  it("uses the full frequency-domain progress revision key in progress hooks", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const hookSource = source.slice(
      source.indexOf("export function useFrequencyDomainResponseProgressResource"),
      source.indexOf("export function useFrequencyDomainResponseDiagnosticsResource"),
    );

    expect(hookSource).toContain(
      "resolveRevision: frequencyDomainSweepProgressRevision",
    );
    expect(hookSource).toContain(
      "resourceKey: ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_PROGRESS_V1_PATH",
    );
    expect(hookSource).toContain(
      "resourceKey: ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_CANCEL_REQUESTED_V1_PATH",
    );
  });

  it("exposes the hysteresis angular family as a revision-gated analysis resource", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const hookSource = source.slice(
      source.indexOf("export function useHysteresisFamilyResource"),
      source.indexOf("export function useHysteresisMinorLoopsResource"),
    );

    expect(ANALYSIS_HYSTERESIS_FAMILY_PATH).toBeTruthy();
    expect(hookSource).toMatch(/api\.analysis\.hysteresis\s*\.family/);
    expect(hookSource).toContain(
      "ignoreMissingResource<HysteresisAngularFamilyResource>",
    );
    expect(hookSource).toContain(
      "resourceKey = stageId",
    );
    expect(hookSource).toContain(
      "resolveRevision: (data) => data?.revision ?? null",
    );
  });

  it("exposes hysteresis bookmarks as a revision-gated analysis resource", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const hookSource = source.slice(
      source.indexOf("export function useHysteresisBookmarksResource"),
      source.indexOf("export function useHysteresisBranchesResource"),
    );

    expect(ANALYSIS_HYSTERESIS_BOOKMARKS_PATH).toBeTruthy();
    expect(hookSource).toMatch(/api\.analysis\.hysteresis\s*\.bookmarks/);
    expect(hookSource).toContain(
      "ignoreMissingResource<HysteresisBookmarksResource>",
    );
    expect(hookSource).toContain("resourceKey = stageId");
    expect(hookSource).toContain(
      "resolveRevision: (data) => data?.revision ?? null",
    );
  });

  it("exposes hysteresis points as a revision-gated analysis resource", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const hookSource = source.slice(
      source.indexOf("export function useHysteresisPointsResource"),
      source.indexOf("export function useHysteresisMetricsResource"),
    );

    expect(ANALYSIS_HYSTERESIS_POINTS_PATH).toBeTruthy();
    expect(hookSource).toMatch(/api\.analysis\.hysteresis\s*\.points/);
    expect(hookSource).toContain(
      "ignoreMissingResource<HysteresisPointsResource>",
    );
    expect(hookSource).toContain(
      "useSessionScopedResource<HysteresisPointsResource | null>",
    );
    expect(hookSource).toContain(
      "resolveRevision: (data) => data?.revision ?? null",
    );
  });

  it("exposes hysteresis metrics as a revision-gated analysis resource", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const hookSource = source.slice(
      source.indexOf("export function useHysteresisMetricsResource"),
      source.indexOf("export function useHysteresisSaturationResource"),
    );

    expect(ANALYSIS_HYSTERESIS_METRICS_PATH).toBeTruthy();
    expect(hookSource).toMatch(/api\.analysis\.hysteresis\s*\.metrics/);
    expect(hookSource).toContain(
      "ignoreMissingResource<HysteresisMetricsResource>",
    );
    expect(hookSource).toContain(
      "useSessionScopedResource<HysteresisMetricsResource | null>",
    );
    expect(hookSource).toContain(
      "resolveRevision: (data) => data?.revision ?? null",
    );
  });

  it("exposes hysteresis saturation as a revision-gated analysis resource", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const hookSource = source.slice(
      source.indexOf("export function useHysteresisSaturationResource"),
      source.indexOf("export function useHysteresisAdaptiveRefinementResource"),
    );

    expect(ANALYSIS_HYSTERESIS_SATURATION_PATH).toBeTruthy();
    expect(hookSource).toMatch(/api\.analysis\.hysteresis\s*\.saturation/);
    expect(hookSource).toContain(
      "ignoreMissingResource<HysteresisSaturationResource>",
    );
    expect(hookSource).toContain(
      "useSessionScopedResource<HysteresisSaturationResource | null>",
    );
    expect(hookSource).toContain(
      "resolveRevision: (data) => data?.revision ?? null",
    );
  });

  it("exposes hysteresis adaptive refinement as a revision-gated analysis resource", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const hookSource = source.slice(
      source.indexOf("export function useHysteresisAdaptiveRefinementResource"),
      source.indexOf("export type HysteresisBranch"),
    );

    expect(ANALYSIS_HYSTERESIS_ADAPTIVE_REFINEMENT_PATH).toBeTruthy();
    expect(hookSource).toMatch(/api\.analysis\.hysteresis\s*\.adaptiveRefinement/);
    expect(hookSource).toContain(
      "ignoreMissingResource<HysteresisAdaptiveRefinementResource>",
    );
    expect(hookSource).toContain(
      "useSessionScopedResource<HysteresisAdaptiveRefinementResource | null>",
    );
    expect(hookSource).toContain(
      "resolveRevision: (data) => data?.revision ?? null",
    );
  });

  it("exposes hysteresis branches as a revision-gated analysis resource", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const hookSource = source.slice(
      source.indexOf("export function useHysteresisBranchesResource"),
      source.indexOf("export function useHysteresisFamilyResource"),
    );

    expect(ANALYSIS_HYSTERESIS_BRANCHES_PATH).toBeTruthy();
    expect(hookSource).toMatch(/api\.analysis\.hysteresis\s*\.branches/);
    expect(hookSource).toContain(
      "ignoreMissingResource<HysteresisBranchesResource>",
    );
    expect(hookSource).toContain(
      "useSessionScopedResource<HysteresisBranchesResource | null>",
    );
    expect(hookSource).toContain(
      "resolveRevision: (data) => data?.revision ?? null",
    );
  });

  it("exposes hysteresis minor loops as a revision-gated analysis resource", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const hookSource = source.slice(
      source.indexOf("export function useHysteresisMinorLoopsResource"),
      source.indexOf("export function useHysteresisPointResource"),
    );

    expect(ANALYSIS_HYSTERESIS_MINOR_LOOPS_PATH).toBeTruthy();
    expect(hookSource).toMatch(/api\.analysis\.hysteresis\s*\.minorLoops/);
    expect(hookSource).toContain(
      "ignoreMissingResource<HysteresisMinorLoopsResource>",
    );
    expect(hookSource).toContain(
      "useSessionScopedResource<HysteresisMinorLoopsResource | null>",
    );
    expect(hookSource).toContain(
      "resolveRevision: (data) => data?.revision ?? null",
    );
  });

  it("exposes hysteresis reversal fields as a revision-gated analysis resource", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const hookSource = source.slice(
      source.indexOf("export function useHysteresisReversalFieldsResource"),
      source.indexOf("export function useFieldCatalogResource"),
    );

    expect(ANALYSIS_HYSTERESIS_REVERSAL_FIELDS_PATH).toBeTruthy();
    expect(hookSource).toMatch(/api\.analysis\.hysteresis\s*\.reversalFields/);
    expect(hookSource).toContain(
      "ignoreMissingResource<HysteresisReversalFieldsResource>",
    );
    expect(hookSource).toContain(
      "useSessionScopedResource<HysteresisReversalFieldsResource | null>",
    );
    expect(hookSource).toContain(
      "resolveRevision: (data) => data?.revision ?? null",
    );
  });

  it("exposes stage-level hysteresis settle trace as a revision-gated analysis resource", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const hookSource = source.slice(
      source.indexOf("export function useHysteresisStageSettleTraceResource"),
      source.indexOf("export function useHysteresisPointResource"),
    );

    expect(ANALYSIS_HYSTERESIS_STAGE_SETTLE_TRACE_PATH).toBeTruthy();
    expect(hookSource).toMatch(/api\.analysis\.hysteresis\s*\.stageSettleTrace/);
    expect(hookSource).toContain(
      "ignoreMissingResource<HysteresisSettleTraceResource>",
    );
    expect(hookSource).toContain(
      "useSessionScopedResource<HysteresisSettleTraceResource | null>",
    );
    expect(hookSource).toContain(
      "resolveRevision: (data) => data?.revision ?? null",
    );
  });

  it("exposes frequency-domain artifact resources through the family facade", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const hookSource = source.slice(
      source.indexOf("export function useFrequencyDomainEigenSpectrumResource"),
      source.indexOf("export function useHysteresisPointsResource"),
    );

    expect(ANALYSIS_FREQUENCY_DOMAIN_EIGEN_SPECTRUM_V2_PATH).toBeTruthy();
    expect(ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_MAGNETIC_SWEEP_PATH).toBeTruthy();
    expect(
      ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_CANCEL_REQUESTED_V1_PATH,
    ).toBeTruthy();
    expect(ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_PROGRESS_V1_PATH).toBeTruthy();
    expect(ANALYSIS_FREQUENCY_DOMAIN_EIGEN_MODE_FIELD_META_PATH).toBeTruthy();
    expect(ANALYSIS_FREQUENCY_DOMAIN_EIGEN_MODE_PATH).toBeTruthy();
    expect(hookSource).toMatch(/frequencyDomain\.eigenSpectrumV2/);
    expect(hookSource).toMatch(/frequencyDomain\.eigenBranchesV2/);
    expect(hookSource).toMatch(/frequencyDomain\.eigenDiagnosticsV2/);
    expect(hookSource).toMatch(/frequencyDomain\.eigenDispersion/);
    expect(hookSource).toMatch(/frequencyDomain\s*\.eigenMode/);
    expect(hookSource).toMatch(/frequencyDomain\.responseMagneticSweep/);
    expect(hookSource).toMatch(/frequencyDomain\s*\.responseCancelRequestedV1/);
    expect(hookSource).toMatch(/frequencyDomain\.responseProgressV1/);
    expect(hookSource).toContain(
      "ignoreMissingResource<FrequencyDomainSweepProgressResource>",
    );
    expect(hookSource).toContain("useMagneticResponseSweepV2Resource");
    expect(hookSource).toContain("useFrequencyResponsePointResource");
    expect(hookSource).toContain("useFrequencyResponseFieldMetaResource");
    expect(hookSource).toMatch(/frequencyDomain\.eigenModeFieldMeta/);
    expect(hookSource).toContain(
      "ANALYSIS_FREQUENCY_DOMAIN_EIGEN_SPECTRUM_V2_PATH",
    );
    expect(hookSource).toContain(
      "ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_PROGRESS_V1_PATH",
    );
    expect(hookSource).toContain(
      "ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_CANCEL_REQUESTED_V1_PATH",
    );
    expect(hookSource).toContain(
      "ANALYSIS_FREQUENCY_DOMAIN_EIGEN_MODE_FIELD_META_PATH",
    );
    expect(hookSource).toContain("ANALYSIS_FREQUENCY_DOMAIN_EIGEN_MODE_PATH");
  });

  it("keeps frequency-domain resource hooks free of raw v2 endpoint strings", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const hookSource = source.slice(
      source.indexOf("export function useFrequencyDomainManifestResource"),
      source.indexOf("export function useHysteresisPointsResource"),
    );
    const frequencyDomainFamilyPath =
      ANALYSIS_FREQUENCY_DOMAIN_MANIFEST_V1_PATH.replace("/manifest.v1", "");

    expect(hookSource).not.toContain(frequencyDomainFamilyPath);
  });

  it("retains identity from stale status data and accepts an explicit no-run identity", () => {
    const statusData = statusWith({
      run: null,
      sessionEpoch: "epoch-current",
      sessionId: "session-current",
    });
    const identity = selectStageExecutionSessionIdentity({
      data: statusData,
      status: "ready",
    });

    expect(identity).toEqual({
      runId: null,
      sessionEpoch: "epoch-current",
      sessionId: "session-current",
    });
    expect(
      selectStageExecutionSessionIdentity({
        data: statusData,
        status: "stale",
      }),
    ).toEqual(identity);
    expect(
      selectStageExecutionSessionIdentity({
        data: statusData,
        status: "error",
      }),
    ).toEqual(identity);
    expect(
      selectStageExecutionSessionIdentity({
        data: null,
        status: "error",
      }),
    ).toBeNull();
    expect(
      selectStageExecutionSessionIdentity({
        data: statusData,
        status: "loading",
      }),
    ).toBeNull();
    expect(
      selectStageExecutionSessionIdentity({
        data: statusWith({ sessionId: "  " }),
        status: "ready",
      }),
    ).toBeNull();

    const activeRun = {
      run_id: "run-current",
    } as NonNullable<LiveStatusResource["run"]>;
    expect(
      selectStageExecutionSessionIdentity({
        data: statusWith({ run: activeRun }),
        status: "ready",
      })?.runId,
    ).toBe("run-current");
  });

  it.each(["frequency_response", "flat_frequency_response"])(
    "refreshes the scoped sweep once per %s publication, even after the active stage moves on",
    (kind) => {
      const stage = {
        index: 0, stage_id: "rf", kind, status: "completed", converged: true,
        completed_at_unix_ms: 1234,
      };
      const scope = { sessionId: "one", sessionEpoch: "1", requestScopeEpoch: "api:2" };
      const execution: StageExecutionResource = {
        revision: 5, run_id: "run", runtime_state: "completed",
        session_id: scope.sessionId, session_epoch: scope.sessionEpoch,
        request_scope_epoch: scope.requestScopeEpoch,
        active_stage_index: null, active_stage_kind: null,
        completed_stage_indexes: [0], stage_statuses: ["completed"], stages: [stage], total_stages: 1,
      };
      const refresh = (patch: Partial<StageExecutionResource>) =>
        completedResponseSweepRefresh({ ...execution, ...patch }, scope);
      const published = refresh({});
      expect(published?.resourceKey).toBe(
        "session=one&epoch=1&request_scope_epoch=api%3A2|" +
          ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_MAGNETIC_SWEEP_PATH,
      );
      expect(refresh({ revision: 6 })).toEqual(published);
      expect(refresh({ run_id: "next" })?.revision).not.toEqual(published?.revision);
      expect(refresh({ stages: [{ ...stage, completed_at_unix_ms: 5678 }] })?.revision)
        .not.toEqual(published?.revision);
      for (const status of ["pending", "running", "cancelled", "failed"]) {
        expect(refresh({ stages: [{ ...stage, status }] })).toBeNull();
      }
      expect(refresh({ stages: [{ ...stage, kind: "relax" }] })).toBeNull();
      expect(refresh({ session_id: "old" })).toBeNull();
      expect(refresh({ session_epoch: "old" })).toBeNull();
      expect(refresh({ request_scope_epoch: "old" })).toBeNull();
      expect(refresh({ run_id: "" })).toBeNull();
    },
  );

  it(
    "matches stage execution only to the exact session, epoch, and run tuple",
    () => {
      const identity = {
        runId: "run-current",
        sessionEpoch: "epoch-current",
        sessionId: "session-current",
      };
      const execution: StageExecutionResource = {
        active_stage_index: null,
        active_stage_kind: null,
        completed_stage_indexes: [],
        revision: 4,
        run_id: "run-current",
        runtime_state: "running",
        request_scope_epoch: "test-api:session-current",
        session_epoch: "epoch-current",
        session_id: "session-current",
        stage_statuses: [],
        stages: [],
        total_stages: 0,
      };

      expect(stageExecutionMatchesSessionIdentity(execution, identity)).toBe(
        true,
      );
      expect(
        stageExecutionMatchesSessionIdentity(
          { ...execution, session_id: "session-old" },
          identity,
        ),
      ).toBe(false);
      expect(
        stageExecutionMatchesSessionIdentity(
          { ...execution, session_epoch: "epoch-old" },
          identity,
        ),
      ).toBe(false);
      expect(
        stageExecutionMatchesSessionIdentity(
          { ...execution, run_id: "run-old" },
          identity,
        ),
      ).toBe(false);
      const noRunIdentity = { ...identity, runId: null };
      // Current API resources require a run ID. Construct the legacy runtime
      // payload explicitly to retain the comparator's exact-null regression.
      const legacyNoRunExecution = { ...execution };
      Object.defineProperty(legacyNoRunExecution, "run_id", { value: null });
      expect(
        stageExecutionMatchesSessionIdentity(legacyNoRunExecution, noRunIdentity),
      ).toBe(true);
      expect(
        stageExecutionMatchesSessionIdentity(null, noRunIdentity),
      ).toBe(false);
      expect(
        stageExecutionMatchesSessionIdentity(execution, noRunIdentity),
      ).toBe(false);
      expect(
        stageExecutionSessionIdentityEquals(identity, {
          ...identity,
          sessionEpoch: "epoch-old",
        }),
      ).toBe(false);
    },
  );

  it("does not load stage execution for idle command controls", () => {
    expect(
      shouldLoadRuntimeStageExecution(true, statusWith()),
    ).toBe(false);
    expect(shouldLoadRuntimeStageExecution(true, null)).toBe(false);
    expect(
      shouldLoadRuntimeStageExecution(
        true,
        statusWith({ resources: { stages_revision: 9 } }),
      ),
    ).toBe(true);
  });

  it("loads command queue only after status reports a command revision", () => {
    expect(shouldLoadRuntimeCommandQueue(true, statusWith())).toBe(false);
    expect(shouldLoadRuntimeCommandQueue(false, statusWith({
      resources: { commands_revision: 3 },
    }))).toBe(false);
    expect(
      shouldLoadRuntimeCommandQueue(
        true,
        statusWith({ resources: { commands_revision: 3 } }),
      ),
    ).toBe(true);
  });

  it("loads mesh build resources only after a mesh build revision exists", () => {
    expect(shouldLoadRuntimeMeshBuild(true, statusWith())).toBe(false);
    expect(
      shouldLoadRuntimeMeshBuild(
        true,
        statusWith({ resources: { mesh_build_revision: 4 } }),
      ),
    ).toBe(true);
  });

  it("loads mesh summaries after either mesh or mesh-build data exists", () => {
    expect(shouldLoadRuntimeMeshSummary(true, statusWith())).toBe(false);
    expect(
      shouldLoadRuntimeMeshSummary(
        true,
        statusWith({ resources: { mesh_build_revision: 4 } }),
      ),
    ).toBe(true);
    expect(
      shouldLoadRuntimeMeshSummary(
        true,
        statusWith({ resources: { mesh_revision: 5 } }),
      ),
    ).toBe(true);
  });

  it("loads shared-domain manifest for FEM with a mesh or domain revision", () => {
    expect(
      shouldLoadRuntimeMeshManifest(
        true,
        statusWith({
          discretization: "fem",
          resources: { domain_generation_id: "0" },
        }),
      ),
    ).toBe(false);
    expect(
      shouldLoadRuntimeMeshManifest(
        true,
        statusWith({ resources: { mesh_revision: 5 } }),
      ),
    ).toBe(false);
    expect(
      shouldLoadRuntimeMeshManifest(
        true,
        statusWith({
          discretization: "fem",
          resources: { mesh_revision: 5 },
        }),
      ),
    ).toBe(true);
    expect(
      shouldLoadRuntimeMeshManifest(
        true,
        statusWith({
          discretization: "fem",
          resources: { domain_generation_id: "5", mesh_revision: 0 },
        }),
      ),
    ).toBe(true);
    expect(
      shouldLoadRuntimeMeshManifest(
        true,
        statusWith({
          explicitTopology: true,
          resources: { mesh_revision: 5 },
        }),
      ),
    ).toBe(false);
  });

  it("uses the active FEM lane when the legacy domain field still says FDM", () => {
    const status = statusWith({ resources: { mesh_revision: 5 } });
    status.domain.discretization = "fdm";
    status.capabilities.active_lane = {
      ...status.capabilities.active_lane,
      authored: { ...status.capabilities.active_lane.authored, discretization: "fem" },
      requested: { ...status.capabilities.active_lane.requested, discretization: "fem" },
      resolved: {
        ...(status.capabilities.active_lane.resolved ??
          status.capabilities.active_lane.requested),
        discretization: "fem",
      },
    };

    expect(shouldLoadRuntimeMeshManifest(true, status)).toBe(true);
  });

  it("loads published FEM facts without resolving an execution lane", () => {
    const status = statusWith({ discretization: "fem", explicitTopology: true,
      resources: { mesh_revision: 2, domain_generation_id: "0" } });
    status.capabilities.active_lane.authored = {
      ...status.capabilities.active_lane.authored, backend: "fem", discretization: "fem",
    };
    status.capabilities.active_lane.resolved = null;
    expect(hasPublishedFemMeshEvidence(status)).toBe(true);
    expect(shouldLoadRuntimeMeshManifest(true, status)).toBe(true);
    expect(shouldLoadRuntimeMeshManifest(false, status)).toBe(false);
    expect(status.capabilities.active_lane.resolved).toBeNull();
    const previous = structuredClone(status);
    status.capabilities.active_lane.authored.backend = "fdm";
    expect(hasPublishedFemMeshEvidence(status)).toBe(false);
    expect(shouldLoadRuntimeMeshManifest(true, status)).toBe(false);
    expect(runtimeCommandControlSessionStatusEquals(previous, status)).toBe(false);
    expect(studyRuntimeCommandSessionStatusEquals(
      selectStudyRuntimeCommandSessionStatus({ data: previous }),
      selectStudyRuntimeCommandSessionStatus({ data: status }),
    )).toBe(false);
  });

  it("requires published evidence and rejects stale or conflicting lane hints", () => {
    const status = statusWith({ discretization: "fem", explicitTopology: true,
      resources: { mesh_revision: 2, domain_generation_id: "0" } });
    status.capabilities.active_lane.authored = {
      ...status.capabilities.active_lane.authored, backend: "fem", discretization: "fem",
    };
    status.capabilities.active_lane.resolved = null;
    const variants = [
      { ...status, capabilities: { ...status.capabilities, explicit_topology: false } },
      { ...status, resources: { ...status.resources, mesh_revision: 0 } },
      { ...status, domain: { ...status.domain, discretization: "fdm" } },
      { ...status, capabilities: { ...status.capabilities, active_lane: null } },
      { ...status, capabilities: { ...status.capabilities, active_lane: {
        ...status.capabilities.active_lane, resolved: { backend: "fdm", discretization: "fdm" },
      } } },
      { ...status, capabilities: { ...status.capabilities, active_lane: {
        ...status.capabilities.active_lane, resolved: { backend: "fdm", discretization: "fem" },
      } } },
      { ...status, capabilities: { explicit_topology: true, active_lane_discretization: "fem" } },
    ];
    for (const variant of variants) expect(hasPublishedFemMeshEvidence(variant)).toBe(false);
  });

  it("fails closed for an unresolved active lane instead of using requested FEM", () => {
    const status = statusWith({ resources: { mesh_revision: 5 } });
    status.domain.discretization = "fdm";
    status.capabilities.active_lane = {
      ...status.capabilities.active_lane,
      requested: { ...status.capabilities.active_lane.requested, discretization: "fem" },
      resolved: null,
    };

    expect(shouldLoadRuntimeMeshManifest(true, status)).toBe(false);
  });

  it("fails closed when the active lane field is present but null", () => {
    const status = statusWith({ resources: { mesh_revision: 5 } });
    status.domain.discretization = "fdm";
    status.capabilities = {
      ...status.capabilities,
      active_lane: null,
    } as unknown as typeof status.capabilities;

    expect(shouldLoadRuntimeMeshManifest(true, status)).toBe(false);
  });

  it("lets a declared lane override stale explicit-topology flags", () => {
    const activeFdm = statusWith({
      discretization: "fdm",
      explicitTopology: true,
      resources: { mesh_revision: 5 },
    });
    activeFdm.domain.discretization = "fem";
    expect(shouldLoadRuntimeMeshManifest(true, activeFdm)).toBe(false);

    const unresolved = statusWith({
      discretization: "fem",
      explicitTopology: true,
      resources: { mesh_revision: 5 },
    });
    unresolved.capabilities.active_lane = null as never;
    expect(shouldLoadRuntimeMeshManifest(true, unresolved)).toBe(false);
  });

  it("keeps the legacy explicit-topology gate only when no lane was projected", () => {
    const legacy = statusWith({
      discretization: "fem",
      explicitTopology: true,
      resources: { mesh_revision: 5 },
    });
    delete (legacy.capabilities as unknown as Record<string, unknown>).active_lane;

    expect(shouldLoadRuntimeMeshManifest(true, legacy)).toBe(true);
  });

  it("loads current run and scalar resources only after status points at data", () => {
    expect(shouldLoadRuntimeCurrentRun(true, statusWith())).toBe(false);
    expect(
      shouldLoadRuntimeCurrentRun(
        true,
        statusWith({
          run: {
            requested_device: "auto",
            resolved_device: "gpu",
            run_id: "run-1",
            selection_reason: "availability_first_gpu_no_qualified_profile",
            solver_steps: 0,
            solver_time: 0,
            stage_count: 1,
            stage_index: 0,
            stage_label: "relax",
            started_at: "0",
          },
        }),
      ),
    ).toBe(true);
    expect(shouldLoadRuntimeScalars(true, statusWith())).toBe(false);
    expect(
      shouldLoadRuntimeScalars(
        true,
        statusWith({ resources: { scalars_revision: 7 } }),
      ),
    ).toBe(true);
  });

  it("gates current solver energy on source-qualified availability and current run identity", () => {
    const staleScalarStatus = statusWith({
      resources: { scalars_revision: 7 },
    });
    const readyZeroEnergyStatus = {
      ...staleScalarStatus,
      energies: { total: 0 },
      solver_energy_current_available: true,
    };

    expect(shouldLoadSolverEnergyCurrent(true, staleScalarStatus)).toBe(false);
    expect(
      shouldLoadSolverEnergyCurrent(true, {
        ...staleScalarStatus,
        solver_energy_current_available: false,
      }),
    ).toBe(false);
    expect(shouldLoadSolverEnergyCurrent(true, readyZeroEnergyStatus)).toBe(true);
    expect(shouldLoadSolverEnergyCurrent(false, readyZeroEnergyStatus)).toBe(false);

    const readyRunStatus = {
      ...readyZeroEnergyStatus,
      run: {
        requested_device: "cpu",
        resolved_device: "cpu",
        run_id: "run-a",
        selection_reason: "explicit_device_request",
        solver_steps: 1,
        solver_time: 0,
        stage_count: 1,
        stage_index: 0,
        stage_label: "relax",
        started_at: "0",
      },
    };
    const nextStageStatus = {
      ...readyRunStatus,
      resources: { ...readyRunStatus.resources, stages_revision: 2 },
    };
    const nextRunStatus = {
      ...readyRunStatus,
      run: { ...readyRunStatus.run, run_id: "run-b" },
    };

    expect(solverEnergyCurrentStatusRevision(nextStageStatus)).not.toBe(
      solverEnergyCurrentStatusRevision(readyRunStatus),
    );
    expect(solverEnergyCurrentStatusRevision(nextRunStatus)).not.toBe(
      solverEnergyCurrentStatusRevision(readyRunStatus),
    );
    const resource = {
      step: 1,
      time_seconds: 0,
      revision: 1,
      total: 0,
      source_identity: solverEnergyCurrentStatusForResource(readyRunStatus),
    };
    expect(solverEnergyCurrentDataForStatus(resource, readyRunStatus)).toBe(resource);
    expect(solverEnergyCurrentDataForStatus(resource, nextRunStatus)).toBeNull();
    expect(solverEnergyCurrentDataForStatus(resource, nextStageStatus)).toBeNull();
    expect(solverEnergyCurrentDataForStatus(resource, staleScalarStatus)).toBeNull();
    expect(solverEnergyCurrentDataForStatus(resource, { ...readyRunStatus, solver_energy_current_available: false })).toBeNull();
  });

  it("uses a revision-driven table rows resource without interval polling", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const tableHook = source.slice(
      source.indexOf("export function useTableListResource"),
      source.indexOf("export function useCheckpointCatalogResource"),
    );
    const rowsHook = source.slice(
      source.indexOf("export function useTableRowsResource"),
      source.indexOf("export function useCheckpointCatalogResource"),
    );
    const binaryRowsHook = source.slice(
      source.indexOf("export function useTableRowsBinaryResource"),
      source.indexOf("export function useCheckpointCatalogResource"),
    );

    expect(source).toContain("export function useTableListResource");
    expect(source).toContain("export function useTableResource");
    expect(source).toContain("export function useTableColumnsResource");
    expect(source).toContain("export function useTableRowsResource");
    expect(source).toContain("export function useTableRowsBinaryResource");
    expect(tableHook).toContain(".list(");
    expect(tableHook).toContain(".detail(");
    expect(tableHook).toContain(".columns(");
    expect(tableHook).toContain("api.data.tables");
    expect(rowsHook).toContain(".rows(");
    expect(binaryRowsHook).toContain(".rowsBinary(");
    expect(binaryRowsHook).toContain("pauseLoad = false");
    expect(binaryRowsHook).toContain("pauseLoad,");
    expect(rowsHook).toContain("tableRowsResourceKey");
    expect(binaryRowsHook).toContain("tableRowsBinaryResourceKey");
    expect(rowsHook).toContain("minRefetchIntervalMs");
    expect(binaryRowsHook).toContain("minRefetchIntervalMs");
    expect(tableHook).not.toContain("setInterval");
    expect(DATA_TABLES_PATH).toBe(
      ["", "v2", "sessions", "current", "data", "tables"].join("/"),
    );
    expect(DATA_TABLE_PATH).toBe(
      ["", "v2", "sessions", "current", "data", "tables", "{table_id}"].join("/"),
    );
    expect(DATA_TABLE_COLUMNS_PATH).toBe(
      ["", "v2", "sessions", "current", "data", "tables", "{table_id}", "columns"].join("/"),
    );
    expect(DATA_TABLE_ROWS_PATH).toBe(
      ["", "v2", "sessions", "current", "data", "tables", "{table_id}", "rows"].join("/"),
    );
  });

  it("isolates binary row cache keys by accepted scalar series identity", () => {
    const query = { columns: ["step", "mx"], limit: 5_000 };
    const a1 = tableRowsBinaryResourceKey("default", query, JSON.stringify([
      "run-1", "task-a1", "A1", "default", "attempt-a1", 4,
    ]));
    const b1 = tableRowsBinaryResourceKey("default", query, JSON.stringify([
      "run-1", "task-b1", "B1", "default", "attempt-b1", 4,
    ]));
    const b2 = tableRowsBinaryResourceKey("default", query, JSON.stringify([
      "run-1", "task-b2", "B2", "default", "attempt-b2", 4,
    ]));

    expect(new Set([a1, b1, b2]).size).toBe(3);
    expect(a1).toContain("#binary#series:");
    expect(a1).not.toContain("series_scope=");
  });

  it("exposes dedicated field-sweep and FMR hooks with status-gated resource keys", () => {
    const source = readFileSync(studyRuntimeResourcesUrl, "utf8");
    const hookSource = source.slice(
      source.indexOf("export function useFrequencyDomainEigenFieldSweepResource"),
      source.indexOf("export function useHysteresisPointsResource"),
    );

    expect(ANALYSIS_FREQUENCY_DOMAIN_EIGEN_FIELD_SWEEP_PATH).toBeTruthy();
    expect(ANALYSIS_FREQUENCY_DOMAIN_FMR_PEAKS_PATH).toBeTruthy();
    expect(ANALYSIS_FREQUENCY_DOMAIN_FMR_RESONANCE_FITS_PATH).toBeTruthy();
    expect(ANALYSIS_FREQUENCY_DOMAIN_FMR_KITTEL_FIT_PATH).toBeTruthy();
    expect(hookSource).toMatch(/frequencyDomain\s*\.\s*eigenFieldSweep/);
    expect(hookSource).toMatch(/frequencyDomain\s*\.\s*fmrPeaks/);
    expect(hookSource).toMatch(/frequencyDomain\s*\.\s*fmrResonanceFits/);
    expect(hookSource).toMatch(/frequencyDomain\s*\.\s*fmrKittelFit/);
    expect(hookSource).toContain("ANALYSIS_FREQUENCY_DOMAIN_EIGEN_FIELD_SWEEP_PATH");
    expect(hookSource).toContain("ANALYSIS_FREQUENCY_DOMAIN_FMR_PEAKS_PATH");
    expect(hookSource).toContain("ANALYSIS_FREQUENCY_DOMAIN_FMR_RESONANCE_FITS_PATH");
    expect(hookSource).toContain("ANALYSIS_FREQUENCY_DOMAIN_FMR_KITTEL_FIT_PATH");
    expect(hookSource).toContain("shouldLoadFrequencyDomainManifest(enabled, sessionStatus)");
    expect(hookSource).toContain("ignoreMissingResource<FrequencyDomainJsonArtifactResource>");
  });

  it("changes dedicated frequency-domain artifact revisions when payload identity or reason changes", () => {
    const baseArtifact = {
      artifact_path: "frequency-domain/fmr/peaks.json",
      content_digest: "sha256:one",
      missing_reason: null,
      resource_key: ANALYSIS_FREQUENCY_DOMAIN_FMR_PEAKS_PATH,
      revision: "artifact-revision-1",
      schema_version: "frequency_domain_json_artifact.v1",
      status: "partial",
    };
    const revision = frequencyDomainJsonArtifactRevision(baseArtifact);

    expect(
      frequencyDomainJsonArtifactRevision({
        ...baseArtifact,
        missing_reason: "Only the first peak was published.",
      }),
    ).not.toBe(revision);
    expect(
      frequencyDomainJsonArtifactRevision({
        ...baseArtifact,
        revision: "artifact-revision-2",
      }),
    ).not.toBe(revision);
    expect(
      frequencyDomainJsonArtifactRevision({
        ...baseArtifact,
        content_digest: "sha256:two",
      }),
    ).not.toBe(revision);
  });
});


describe("run performance resource loading budget", () => {
  it("preserves a slow first response before retrying a typed busy conflict", async () => {
    vi.useFakeTimers();
    try {
      const store = new ResourceRuntimeStore<string>();
      const signals: AbortSignal[] = [];
      let calls = 0;
      const load = vi.fn(({ signal }: { signal: AbortSignal }) => {
        signals.push(signal);
        calls += 1;
        if (calls > 1) return Promise.resolve("ready");
        return new Promise<string>((_resolve, reject) => {
          const timer = setTimeout(() => reject(new ControlRoomApiError(
            "observation busy", 409, null, "performance_observation_busy",
          )), 4000);
          signal.addEventListener("abort", () => {
            clearTimeout(timer);
            reject(new DOMException("Aborted", "AbortError"));
          }, { once: true });
        });
      });
      const resourceKey = "diagnostics/performance|slow-first-read";
      const pending = store.ensureLoad({
        resourceKey, load, externalRevision: "attempt-1",
        retryPolicy: RUN_PERFORMANCE_RETRY_POLICY,
      } as never);
      await vi.advanceTimersByTimeAsync(3500);
      expect(load).toHaveBeenCalledTimes(1);
      expect(signals[0]?.aborted).toBe(false);
      await vi.advanceTimersByTimeAsync(500);
      await pending;
      await vi.advanceTimersByTimeAsync(RUN_PERFORMANCE_RETRY_POLICY.retryAfterMs ?? 500);
      expect(load).toHaveBeenCalledTimes(2);
      expect(store.getSnapshot(resourceKey)).toMatchObject({ data: "ready", status: "ready" });
    } finally {
      vi.useRealTimers();
    }
  });

  it("retries eight typed busy conflicts at 500 ms before performance becomes ready", async () => {
    vi.useFakeTimers();
    try {
      const store = new ResourceRuntimeStore<string>();
      const signals: AbortSignal[] = [];
      let calls = 0;
      const load = vi.fn(({ signal }: { signal: AbortSignal }) => {
        signals.push(signal);
        calls += 1;
        if (calls <= 8) {
          return Promise.reject(new ControlRoomApiError(
            "observation busy", 409, null, "performance_observation_busy",
          ));
        }
        return Promise.resolve("ready");
      });
      const resourceKey = "diagnostics/performance|busy-then-ready";
      const pending = store.ensureLoad({
        resourceKey, load, externalRevision: "attempt-1",
        retryPolicy: RUN_PERFORMANCE_RETRY_POLICY,
      } as never);
      await pending;
      for (let expectedCalls = 2; expectedCalls <= 9; expectedCalls += 1) {
        await vi.advanceTimersByTimeAsync(500);
        await vi.waitFor(() => expect(load).toHaveBeenCalledTimes(expectedCalls));
      }
      expect(load).toHaveBeenCalledTimes(9);
      expect(signals).toHaveLength(9);
      expect(signals.every((signal) => !signal.aborted)).toBe(true);
      expect(store.getSnapshot(resourceKey)).toMatchObject({ data: "ready", status: "ready" });
    } finally {
      vi.useRealTimers();
    }
  });
});
