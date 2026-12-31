import { rewriteSessionScopedApiPath } from "./apiRuntimeTarget";
import { openApiV2Path } from "./generated/openapi-v2-paths";

export const API_CONTRACT_VERSION_HEADER = "x-api-contract-version";
export const EXPECTED_API_CONTRACT_VERSION = "1.0.0";
export const SCRIPT_AUTHORING_PIN_HEADER = "x-fullmag-authoring-pin";

export const PLATFORM_INDEX_PATH = openApiV2Path(
  "/v2/",
);

export const PLATFORM_ASYNCAPI_PATH = openApiV2Path(
  "/v2/platform/asyncapi.json",
);

export const PLATFORM_ASYNCAPI_DOCS_PATH = openApiV2Path(
  "/v2/platform/docs/asyncapi",
);

export const PLATFORM_CAPABILITIES_PATH = openApiV2Path(
  "/v2/platform/capabilities",
);

export const PLATFORM_DSL_SCHEMA_PATH = openApiV2Path(
  "/v2/platform/dsl-schema",
);

export const PLATFORM_GPUS_PATH = openApiV2Path(
  "/v2/platform/gpus",
);

export const PLATFORM_GPUS_RECOMMEND_PATH = openApiV2Path(
  "/v2/platform/gpus/recommend",
);

export const PLATFORM_HEALTH_PATH = openApiV2Path(
  "/v2/platform/health",
);

export const PLATFORM_RUNTIME_SERVICE_PATH = openApiV2Path(
  "/v2/platform/runtime-service",
);

export const PLATFORM_PUBLIC_CONTEXT_PATH = openApiV2Path(
  "/v2/platform/public-context",
);

export const PLATFORM_RUNTIME_CONTEXT_PATH = openApiV2Path(
  "/v2/platform/runtime-context",
);

export const PLATFORM_MICROLAB_SESSION_PATH = openApiV2Path(
  "/v2/platform/microlab/session",
);

export const PLATFORM_MICROLAB_DEVICE_PATH = openApiV2Path(
  "/v2/platform/microlab/device",
);

export const PLATFORM_MICROLAB_RUNNERS_PATH = openApiV2Path(
  "/v2/platform/microlab/runners",
);
export const PLATFORM_MICROLAB_RUNNERS_READINESS_PATH = openApiV2Path(
  "/v2/platform/microlab/runners/readiness",
);
export const PLATFORM_MICROLAB_RUNNERS_DETAIL_PATH = openApiV2Path(
  "/v2/platform/microlab/runners/{runner_id}",
);
export const PLATFORM_MICROLAB_RUNNERS_LOG_PATH = openApiV2Path(
  "/v2/platform/microlab/runners/{runner_id}/log",
);
export const PLATFORM_MICROLAB_RUNNERS_CONTROL_PATH = openApiV2Path(
  "/v2/platform/microlab/runners/{runner_id}/control",
);

export const PLATFORM_MICROLAB_QUEUE_PATH = openApiV2Path("/v2/platform/microlab/queue");
export const PLATFORM_MICROLAB_CHUNK_PATH = openApiV2Path("/v2/platform/microlab/chunk");

export const PLATFORM_MICROLAB_WORKSPACE_PATH = openApiV2Path(
  "/v2/platform/microlab/workspace",
);

export const PLATFORM_MICROLAB_POOLS_PATH = openApiV2Path(
  "/v2/platform/microlab/pools",
);

export const PLATFORM_MICROLAB_POOL_DETAIL_PATH = openApiV2Path(
  "/v2/platform/microlab/pools/{pool_id}",
);

export const PLATFORM_MICROLAB_POOL_CONTROL_PATH = openApiV2Path(
  "/v2/platform/microlab/pools/{pool_id}/control",
);

export const PLATFORM_MICROLAB_STUDY_SWEEPS_PLAN_PATH = openApiV2Path(
  "/v2/platform/microlab/study-sweeps/plan",
);

export const PLATFORM_MICROLAB_STUDY_SWEEPS_RUNS_PATH = openApiV2Path(
  "/v2/platform/microlab/study-sweeps/runs",
);

export const PLATFORM_MICROLAB_STUDY_SWEEPS_RUN_DETAIL_PATH = openApiV2Path(
  "/v2/platform/microlab/study-sweeps/runs/{pool_id}",
);

export const PLATFORM_MICROLAB_STUDY_SWEEPS_FMR_MAP_PATH = openApiV2Path(
  "/v2/platform/microlab/study-sweeps/runs/{pool_id}/fmr-map",
);

export const PLATFORM_MICROLAB_STUDY_SWEEPS_RUN_CANCEL_PATH = openApiV2Path(
  "/v2/platform/microlab/study-sweeps/runs/{pool_id}/cancel",
);

export const PLATFORM_MICROLAB_STUDY_SWEEPS_RUN_RETRY_PATH = openApiV2Path(
  "/v2/platform/microlab/study-sweeps/runs/{pool_id}/retry",
);

export const PLATFORM_MICROLAB_REMOTE_ENGINE_CATALOG_PATH = openApiV2Path(
  "/v2/platform/microlab/remote-engine/catalog",
);

export const PLATFORM_MICROLAB_REMOTE_ENGINE_STATE_PATH = openApiV2Path(
  "/v2/platform/microlab/remote-engine/state",
);

export const PLATFORM_MICROLAB_REMOTE_ENGINE_POLICY_PATH = openApiV2Path(
  "/v2/platform/microlab/remote-engine/policy",
);

export const PLATFORM_MICROLAB_REMOTE_ENGINE_RESERVATIONS_PATH = openApiV2Path(
  "/v2/platform/microlab/remote-engine/reservations",
);

export const PLATFORM_MICROLAB_REMOTE_ENGINE_RESERVATION_CONTROL_PATH = openApiV2Path(
  "/v2/platform/microlab/remote-engine/reservations/{reservation_id}/control",
);

export const PLATFORM_MICROLAB_REMOTE_ENGINE_PLAN_PATH = openApiV2Path(
  "/v2/platform/microlab/remote-engine/plan",
);

export const PLATFORM_MICROLAB_REMOTE_ENGINE_RUNS_PATH = openApiV2Path(
  "/v2/platform/microlab/remote-engine/runs",
);

export const PLATFORM_MICROLAB_REMOTE_ENGINE_RUN_DETAIL_PATH = openApiV2Path(
  "/v2/platform/microlab/remote-engine/runs/{run_id}",
);

export const PLATFORM_MICROLAB_REMOTE_ENGINE_RUN_CONTROL_PATH = openApiV2Path(
  "/v2/platform/microlab/remote-engine/runs/{run_id}/control",
);

export const PLATFORM_OPENAPI_PATH = openApiV2Path(
  "/v2/platform/openapi.json",
);

export const SESSIONS_PATH = openApiV2Path(
  "/v2/sessions",
);

export const SESSION_BY_ID_PATH = openApiV2Path(
  "/v2/sessions/{session_id}",
);

export const SESSION_PREVIEWS_PATH = openApiV2Path("/v2/sessions/previews");
export const SESSION_PREVIEW_FROM_SCRIPT_PATH = openApiV2Path("/v2/sessions/previews/from-script");
export const SESSION_PREVIEW_PATH = openApiV2Path("/v2/sessions/previews/{session_id}");

export const SESSION_EVENTS_WS_PATH = openApiV2Path(
  "/v2/sessions/current/events/ws",
);

export const SESSION_EVENTS_COMMUNICATION_POLICY_PATH = openApiV2Path(
  "/v2/sessions/current/events/communication-policy",
);

export const SESSION_CURRENT_PATH = openApiV2Path(
  "/v2/sessions/current",
);

export const SESSION_STATUS_PATH = openApiV2Path(
  "/v2/sessions/current/status",
);

export const SESSION_THUMBNAIL_PATH = openApiV2Path(
  "/v2/sessions/current/thumbnail",
);

/** Revision-stamped thumbnail URL for a live session, scoped to `{session_id}`. */
export function sessionThumbnailUrl(
  baseUrl: string,
  sessionId: string,
  revision?: string | null,
): string {
  const normalizedBase = baseUrl.replace(/\/+$/, "");
  const path = rewriteSessionScopedApiPath(SESSION_THUMBNAIL_PATH, sessionId);
  const base = `${normalizedBase}${path}`;
  return revision ? `${base}?v=${encodeURIComponent(revision)}` : base;
}

export const SESSION_GPU_RESERVATION_PATH = openApiV2Path(
  "/v2/sessions/current/gpu-reservation",
);

/** External clients (e.g. Python live scripts) present in the current session. */
export const SESSION_CLIENTS_PATH = openApiV2Path(
  "/v2/sessions/current/clients",
);

export const SESSION_CLIENT_PATH = openApiV2Path(
  "/v2/sessions/current/clients/{client_id}",
);

/** Fullmag instances on this host, one per Control Room origin (ADR 0069). */
export const PLATFORM_INSTANCES_PATH = openApiV2Path("/v2/platform/instances");

export const ANALYSIS_FDM_BLOCH_JOBS_PATH = openApiV2Path(
  "/v2/analysis/postprocessing/fdm-bloch/jobs",
);
export const ANALYSIS_FDM_BLOCH_JOB_PATH = openApiV2Path(
  "/v2/analysis/postprocessing/fdm-bloch/jobs/{job_id}",
);
export const ANALYSIS_FDM_BLOCH_CANCEL_PATH = openApiV2Path(
  "/v2/analysis/postprocessing/fdm-bloch/jobs/{job_id}/cancel",
);
export const ANALYSIS_FDM_BLOCH_MODE_PATH = openApiV2Path(
  "/v2/analysis/postprocessing/fdm-bloch/jobs/{job_id}/modes/{sample_index}/{mode_index}",
);

export const ANALYSIS_FREQUENCY_RESPONSE_MAGNETIC_SWEEP_V1_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/frequency-response/magnetic-sweep.v1",
);

export const ANALYSIS_SPIN_WAVE_GAMMA_V1_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/spin-wave/gamma.v1",
);

export const ANALYSIS_DYNAMIC_STRUCTURE_FACTOR_V1_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/spin-wave/dynamic-structure-factor.v1",
);

export const ANALYSIS_RESULT_DATASETS_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/results/runs/{run_id}/datasets",
);

export const ANALYSIS_RESULT_DATASET_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/results/runs/{run_id}/datasets/{dataset_id}",
);

export const ANALYSIS_RESULT_AXIS_VALUES_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/results/runs/{run_id}/datasets/{dataset_id}/axes/{axis_id}/values",
);

export const ANALYSIS_RESULT_SAMPLES_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/results/runs/{run_id}/datasets/{dataset_id}/samples",
);

export const ANALYSIS_RESULT_ITEMS_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/results/runs/{run_id}/datasets/{dataset_id}/items",
);

export const ANALYSIS_RESULT_ITEM_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/results/runs/{run_id}/datasets/{dataset_id}/items/{item_id}",
);

export const ANALYSIS_RESULT_BRANCHES_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/results/runs/{run_id}/datasets/{dataset_id}/branches",
);

export const ANALYSIS_RESULT_BRANCH_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/results/runs/{run_id}/datasets/{dataset_id}/branches/{branch_id}",
);

export const ANALYSIS_RESULT_BRANCH_POINTS_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/results/runs/{run_id}/datasets/{dataset_id}/branches/{branch_id}/points",
);

export const ANALYSIS_RESULT_RELATIONS_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/results/runs/{run_id}/datasets/{dataset_id}/relations",
);

export const ANALYSIS_RESULT_RELATION_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/results/runs/{run_id}/datasets/{dataset_id}/relations/{relation_id}",
);

export const ANALYSIS_RESULT_PROJECTION_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/results/runs/{run_id}/datasets/{dataset_id}/projections/{projection_id}",
);

export const ANALYSIS_OBJECT_TOPOLOGICAL_CHARGE_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/extensions/objects/{object_id}/topological-charge",
);

export const ANALYSIS_MFM_LIFT_SCAN_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/extensions/mfm-lift-scan",
);

export const ANALYSIS_RUN_MFM_LIFT_SCAN_PATH = openApiV2Path(
  "/v2/analysis/runs/{run_id}/mfm-lift-scans/{scan_id}",
);

export const ANALYSIS_ANALYTICAL_MODEL_INSPECT_RECORD_PATH = openApiV2Path(
  "/v2/analysis/analytical-models/inspect-record",
);

export const ANALYSIS_ANALYTICAL_MODEL_EVALUATE_PATH = openApiV2Path(
  "/v2/analysis/analytical-models/{model_id}/evaluate",
);

export const ANALYSIS_ANALYTICAL_MODEL_FIT_PATH = openApiV2Path(
  "/v2/analysis/analytical-models/{model_id}/fit",
);

export const ANALYSIS_ANALYTICAL_MODEL_VALIDATE_PATH = openApiV2Path(
  "/v2/analysis/analytical-models/{model_id}/validate",
);

export const ANALYSIS_FREQUENCY_DOMAIN_MANIFEST_V1_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/frequency-domain/manifest.v1",
);

export const ANALYSIS_FREQUENCY_DOMAIN_EIGEN_SPECTRUM_V2_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/frequency-domain/eigen/spectrum.v2",
);

export const ANALYSIS_FREQUENCY_DOMAIN_EIGEN_SPECTRUM_V3_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/frequency-domain/eigen/spectrum.v3",
);

export const RUN_EIGEN_FOURIER_SPECTRUM_V2_PATH = openApiV2Path(
  "/v2/analysis/runs/{run_id}/frequency-domain/eigen/fourier-spectrum.v2",
);
export const RUN_EIGEN_FOURIER_QUERY_PATH = openApiV2Path(
  "/v2/analysis/runs/{run_id}/frequency-domain/eigen/fourier-query",
);
export const SESSION_EIGEN_FOURIER_QUERY_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/frequency-domain/eigen/fourier-query",
);

export const ANALYSIS_FREQUENCY_DOMAIN_EIGEN_FOURIER_SPECTRUM_V1_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/frequency-domain/eigen/fourier-spectrum.v1",
);
export const ANALYSIS_FREQUENCY_DOMAIN_EIGEN_FOURIER_SPECTRUM_V2_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/frequency-domain/eigen/fourier-spectrum.v2",
);

export const ANALYSIS_FREQUENCY_DOMAIN_EIGEN_FIELD_SWEEP_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/frequency-domain/eigen/field-sweep",
);

export const ANALYSIS_FREQUENCY_DOMAIN_EIGEN_BRANCHES_V2_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/frequency-domain/eigen/branches.v2",
);

export const ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DISPERSION_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/frequency-domain/eigen/dispersion",
);

export const ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DIAGNOSTICS_V2_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/frequency-domain/eigen/diagnostics.v2",
);
export const ANALYSIS_FREQUENCY_DOMAIN_EIGEN_SOLVER_DIAGNOSTICS_V1_PATH =
  openApiV2Path(
    "/v2/sessions/current/analysis/frequency-domain/eigen/diagnostics/solver.v1",
  );

export const ANALYSIS_FREQUENCY_DOMAIN_EIGEN_MODE_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/frequency-domain/eigen/modes/{sample_index}/{mode_index}",
);

export const ANALYSIS_FREQUENCY_DOMAIN_EIGEN_MODE_FIELD_META_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/frequency-domain/eigen/mode-field/{sample_index}/{mode_index}/meta",
);

export const ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_MAGNETIC_SWEEP_PATH =
  openApiV2Path(
    "/v2/sessions/current/analysis/frequency-domain/response/magnetic-sweep",
  );

export const ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_PROGRESS_V1_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/frequency-domain/response/progress.v1",
);

export const ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_CANCEL_REQUESTED_V1_PATH =
  openApiV2Path(
    "/v2/sessions/current/analysis/frequency-domain/response/cancel-requested.v1",
  );

export const ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_DIAGNOSTICS_V1_PATH =
  openApiV2Path(
    "/v2/sessions/current/analysis/frequency-domain/response/diagnostics/solver.v1",
  );

export const ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_DIAGNOSTICS_COMPAT_V1_PATH =
  openApiV2Path(
    "/v2/sessions/current/analysis/frequency-domain/response/diagnostics.v1",
  );

export const ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_FREQUENCY_POINT_PATH =
  openApiV2Path(
    "/v2/sessions/current/analysis/frequency-domain/response/frequency-points/{frequency_index}",
  );

export const ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_FIELD_META_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/frequency-domain/response/field/{frequency_index}/meta",
);

export const ANALYSIS_FREQUENCY_DOMAIN_FMR_PEAKS_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/frequency-domain/fmr/peaks",
);

export const ANALYSIS_FREQUENCY_DOMAIN_FMR_RESONANCE_FITS_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/frequency-domain/fmr/resonance-fits",
);

export const ANALYSIS_FREQUENCY_DOMAIN_FMR_KITTEL_FIT_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/frequency-domain/fmr/kittel-fit",
);

export const ANALYSIS_HYSTERESIS_POINTS_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/hysteresis/{stage_id}/points",
);

export const ANALYSIS_HYSTERESIS_METRICS_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/hysteresis/{stage_id}/metrics",
);

export const ANALYSIS_HYSTERESIS_SATURATION_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/hysteresis/{stage_id}/saturation",
);

export const ANALYSIS_HYSTERESIS_ADAPTIVE_REFINEMENT_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/hysteresis/{stage_id}/adaptive-refinement",
);

export const ANALYSIS_HYSTERESIS_BRANCHES_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/hysteresis/{stage_id}/branches",
);

export const ANALYSIS_HYSTERESIS_BOOKMARKS_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/hysteresis/{stage_id}/bookmarks",
);

export const ANALYSIS_HYSTERESIS_FAMILY_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/hysteresis-family/{stage_id}",
);

export const ANALYSIS_HYSTERESIS_FAMILY_VARIANT_POINTS_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/hysteresis-family/{stage_id}/variants/{variant_id}/points",
);

export const ANALYSIS_HYSTERESIS_MINOR_LOOPS_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/hysteresis/{stage_id}/minor-loops",
);

export const ANALYSIS_HYSTERESIS_REVERSAL_FIELDS_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/hysteresis/{stage_id}/reversal-fields",
);

export const ANALYSIS_HYSTERESIS_POINT_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/hysteresis/{stage_id}/steps/{point_id}",
);

export const ANALYSIS_HYSTERESIS_STAGE_SETTLE_TRACE_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/hysteresis/{stage_id}/settle-trace",
);

export const ANALYSIS_HYSTERESIS_SETTLE_TRACE_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/hysteresis/{stage_id}/steps/{point_id}/settle-trace",
);

export const ANALYSIS_HYSTERESIS_SUPERVISOR_LOG_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/hysteresis/{stage_id}/supervisor-log",
);

export const ANALYSIS_HYSTERESIS_SUPERVISOR_COMPARISON_VARIANT_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/hysteresis/{stage_id}/supervisor-comparison-variant",
);

export const ANALYSIS_EIGEN_BRANCHES_V2_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/eigen/branches.v2",
);

export const ANALYSIS_MTJ_BIAS_CURRENT_SWEEP_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/bias-current-sweep/{stage_id}",
);

export const ANALYSIS_MTJ_IV_SWEEP_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/iv-sweep/{stage_id}",
);

export const ANALYSIS_MTJ_RF_FREQUENCY_SWEEP_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/rf-frequency-sweep/{stage_id}",
);

export const ANALYSIS_MTJ_SPATIAL_FFT_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/spatial-fft/{stage_id}",
);

export const ANALYSIS_MTJ_SPATIAL_FFT_FIELD_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/spatial-fft/{stage_id}/field.bin",
);

export const ANALYSIS_PARAMETRIC_CUBE_MANIFEST_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/parametric-cubes/{dataset_id}",
);

export const ANALYSIS_PARAMETRIC_CUBE_TENSOR_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/parametric-cubes/{dataset_id}/tensor.bin",
);

export const ANALYSIS_PARAMETRIC_CUBE_MODE_FIELD_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/parametric-cubes/{dataset_id}/mode-field",
);

export const ANALYSIS_RUN_PARAMETRIC_CUBE_MANIFEST_PATH = openApiV2Path(
  "/v2/analysis/runs/{run_id}/parametric-cubes/{dataset_id}",
);

export const ANALYSIS_RUN_PARAMETRIC_CUBE_TENSOR_PATH = openApiV2Path(
  "/v2/analysis/runs/{run_id}/parametric-cubes/{dataset_id}/tensor.bin",
);

export const ANALYSIS_RUN_PARAMETRIC_CUBE_MODE_FIELD_PATH = openApiV2Path(
  "/v2/analysis/runs/{run_id}/parametric-cubes/{dataset_id}/mode-field",
);

export const MODEL_TUNNEL_BARRIERS_PATH = openApiV2Path(
  "/v2/sessions/current/model/tunnel-barriers",
);

export const MODEL_TUNNEL_BARRIER_PATH = openApiV2Path(
  "/v2/sessions/current/model/tunnel-barriers/{id}",
);

export const MODEL_EXCHANGE_BIAS_INTERFACES_PATH = openApiV2Path(
  "/v2/sessions/current/model/exchange-bias-interfaces",
);

export const MODEL_EXCHANGE_BIAS_INTERFACE_PATH = openApiV2Path(
  "/v2/sessions/current/model/exchange-bias-interfaces/{id}",
);

export const MODEL_INTERFACIAL_ANISOTROPIES_PATH = openApiV2Path(
  "/v2/sessions/current/model/interfacial-anisotropies",
);

export const MODEL_INTERFACIAL_ANISOTROPY_PATH = openApiV2Path(
  "/v2/sessions/current/model/interfacial-anisotropies/{id}",
);

export const MODEL_EXTERNAL_CIRCUITS_PATH = openApiV2Path(
  "/v2/sessions/current/model/external-circuits",
);

export const MODEL_EXTERNAL_CIRCUIT_PATH = openApiV2Path(
  "/v2/sessions/current/model/external-circuits/{id}",
);

export const MODEL_MTJ_VALIDATION_PATH = openApiV2Path(
  "/v2/sessions/current/model/mtj-validation",
);

export const ANALYSIS_EIGEN_DISPERSION_CSV_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/eigen/dispersion.csv",
);

export const ANALYSIS_EIGEN_MODE_V2_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/eigen/modes/{sample_index}/{mode_index}",
);

export const ANALYSIS_EIGEN_SPECTRUM_V2_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/eigen/spectrum.v2",
);

export const ANALYSIS_EIGENMODES_BRANCHES_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/eigenmodes/branches",
);

export const ANALYSIS_EIGENMODES_DISPERSION_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/eigenmodes/dispersion",
);

export const ANALYSIS_EIGENMODE_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/eigenmodes/modes/{mode_id}",
);

export const ANALYSIS_EIGENMODES_SPECTRUM_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/eigenmodes/spectrum",
);

export const DATA_FIELDS_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields",
);

export const DATA_FROZEN_SPINS_RESOLVED_MASK_PATH = openApiV2Path(
  "/v2/sessions/current/data/frozen-spins/resolved-masks/{mask_id}",
);

export const DATA_FIELD_AVAILABILITY_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/availability",
);

export const DATA_PLANAR_FIELD_META_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/planar-monitors/{monitor_id}/meta",
);

export const DATA_PLANAR_FIELD_SCALAR_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/planar-monitors/{monitor_id}/scalar",
);

export const DATA_PLANAR_FIELD_VECTORS_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/planar-monitors/{monitor_id}/vectors",
);

export const DATA_PLANAR_FIELD_EMPTY_MASK_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/planar-monitors/{monitor_id}/empty-mask",
);

export const DATA_PLANAR_FIELD_MESH_OVERLAY_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/planar-monitors/{monitor_id}/mesh-overlay",
);

export const DATA_PLANAR_FIELD_PROBE_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/planar-monitors/{monitor_id}/probe",
);

export const DATA_PLANAR_FIELD_PROFILE_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/planar-monitors/{monitor_id}/profile",
);

export const DATA_PLANAR_FIELD_RENDER_PNG_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/planar-monitors/{monitor_id}/render.png",
);

export const DATA_PLANAR_DEFAULT_FIELD_META_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/planar-default/meta",
);

export const DATA_PLANAR_DEFAULT_FIELD_SCALAR_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/planar-default/scalar",
);

export const DATA_PLANAR_DEFAULT_FIELD_VECTORS_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/planar-default/vectors",
);

export const DATA_PLANAR_DEFAULT_FIELD_EMPTY_MASK_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/planar-default/empty-mask",
);

export const DATA_PLANAR_DEFAULT_FIELD_MESH_OVERLAY_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/planar-default/mesh-overlay",
);

export const DATA_PLANAR_DEFAULT_FIELD_PROBE_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/planar-default/probe",
);

export const DATA_PLANAR_DEFAULT_FIELD_PROFILE_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/planar-default/profile",
);

export const DATA_PLANAR_DEFAULT_FIELD_RENDER_PNG_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/planar-default/render.png",
);

export const DATA_QUANTITIES_PATH = openApiV2Path(
  "/v2/sessions/current/data/quantities",
);

export const DATA_ARTIFACTS_PATH = openApiV2Path(
  "/v2/sessions/current/data/artifacts",
);

export const DATA_ANTENNA_FIELD_SOLUTION_PATH = openApiV2Path(
  "/v2/sessions/current/data/antenna/field-solutions/{solution_id}",
);

export const DATA_ANTENNA_FIELD_SOLUTION_PAYLOAD_PATH = openApiV2Path(
  "/v2/sessions/current/data/antenna/field-solutions/{solution_id}/payloads/{payload_kind}",
);

export const DATA_ANTENNA_STAGE_OUTPUT_CATALOG_PATH = openApiV2Path(
  "/v2/sessions/current/data/antenna/stages/{stage_id}/output-catalog",
);

export const DATA_ANTENNA_EXTERNAL_LEAD_INSPECTION_PATH = openApiV2Path(
  "/v2/sessions/current/data/antenna/stages/{stage_id}/external-lead-inspection",
);

export const DATA_ANTENNA_EXTERNAL_LEAD_INSPECTION_DISPLAY_PATH = openApiV2Path(
  "/v2/sessions/current/data/antenna/stages/{stage_id}/external-lead-inspection/display",
);

export const DATA_ANTENNA_EXTERNAL_LEAD_INSPECTION_PAYLOAD_PATH = openApiV2Path(
  "/v2/sessions/current/data/antenna/stages/{stage_id}/external-lead-inspection/payloads/{payload_kind}",
);

export const DATA_ANTENNA_SOURCE_SPECTRUM_PATH = openApiV2Path(
  "/v2/sessions/current/data/antenna/source-spectra/{output_id}",
);

export const DATA_ANTENNA_SOURCE_SPECTRUM_PAYLOAD_PATH = openApiV2Path(
  "/v2/sessions/current/data/antenna/source-spectra/{output_id}/payloads/{payload_kind}",
);

export const DATA_ARTIFACT_PATH = openApiV2Path(
  "/v2/sessions/current/data/artifacts/{artifact_id}",
);

export const DATA_SCALARS_PATH = openApiV2Path(
  "/v2/sessions/current/data/scalars",
);

export const DATA_TABLE_ROWS_PATH = openApiV2Path(
  "/v2/sessions/current/data/tables/{table_id}/rows",
);

export const DATA_TABLES_PATH = openApiV2Path(
  "/v2/sessions/current/data/tables",
);

export const DATA_TABLE_PATH = openApiV2Path(
  "/v2/sessions/current/data/tables/{table_id}",
);

export const DATA_TABLE_COLUMNS_PATH = openApiV2Path(
  "/v2/sessions/current/data/tables/{table_id}/columns",
);

export const DATA_TABLE_ROWS_BINARY_PATH = openApiV2Path(
  "/v2/sessions/current/data/tables/{table_id}/rows.bin",
);

export const DATA_DOMAIN_META_PATH = openApiV2Path(
  "/v2/sessions/current/data/domain/meta",
);

export const DATA_DOMAIN_FDM_MULTILAYER_LAYOUT_PATH = openApiV2Path(
  "/v2/sessions/current/data/domain/fdm-multilayer-layout",
);

export const DATA_DOMAIN_FDM_MULTILAYER_LAYER_ACTIVE_MASK_PATH = openApiV2Path(
  "/v2/sessions/current/data/domain/fdm-multilayer-layers/{layer_id}/active-mask",
);

export const DATA_DOMAIN_FDM_MULTILAYER_LAYER_REGION_MEMBERSHIP_PATH =
  openApiV2Path(
    "/v2/sessions/current/data/domain/fdm-multilayer-layers/{layer_id}/region-membership",
  );

export const DATA_DOMAIN_FDM_MULTILAYER_LAYER_REGION_MEMBERSHIPS_PATH =
  openApiV2Path(
    "/v2/sessions/current/data/domain/fdm-multilayer-layers/{layer_id}/region-memberships",
  );

export const DATA_DOMAIN_TOPOLOGY_PATH = openApiV2Path(
  "/v2/sessions/current/data/domain/topology",
);

export const DATA_DOMAIN_SLICE_MESH_OVERLAY_PATH = openApiV2Path(
  "/v2/sessions/current/data/domain/slice/mesh-overlay",
);

export const DATA_MATERIAL_FIELDS_PATH = openApiV2Path(
  "/v2/sessions/current/data/material-fields",
);

export const DATA_MATERIAL_FIELD_PATH = openApiV2Path(
  "/v2/sessions/current/data/material-fields/{field_id}",
);

export const DATA_MESH_REGION_MEMBERSHIP_PATH = openApiV2Path(
  "/v2/sessions/current/data/mesh-region-membership/{region_id}",
);

export const DATA_MESH_REGION_MEMBERSHIPS_PATH = openApiV2Path(
  "/v2/sessions/current/data/mesh-region-memberships",
);

export const DATA_FDM_REGION_MEMBERSHIPS_PATH = openApiV2Path(
  "/v2/sessions/current/data/fdm-region-memberships",
);

export const DATA_FDM_REGION_MEMBERSHIP_BINARY_PATH = openApiV2Path(
  "/v2/sessions/current/data/fdm-region-membership",
);

export const DATA_FDM_REGION_MEMBERSHIP_SCOPED_PATH = openApiV2Path(
  "/v2/sessions/current/data/fdm-region-membership/{region_id}",
);

export const DATA_FIELD_META_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/meta",
);

export const DATA_FIELD_PROJECTION_META_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/projection/meta",
);

export const DATA_FIELD_PROJECTION_SCALAR_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/projection/scalar",
);

export const DATA_FIELD_PROJECTION_MATRIX_JSON_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/projection/matrix.json",
);

export const DATA_FIELD_PROJECTION_RENDER_PNG_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/projection/render.png",
);

export const DATA_FIELD_PROJECTION_EMPTY_MASK_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/projection/empty-mask",
);

export const DATA_FIELD_PROJECTION_PROFILE_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/projection/profile",
);

export const DATA_FIELD_SLICE_META_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/samples/slice/meta",
);

export const DATA_FIELD_SLICE_SCALAR_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/samples/slice/scalar",
);

export const DATA_FIELD_SLICE_MATRIX_JSON_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/samples/slice/matrix.json",
);

export const DATA_FIELD_SLICE_RENDER_PNG_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/samples/slice/render.png",
);

export const DATA_FIELD_SLICE_ARROWS_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/samples/slice/arrows",
);

export const DATA_FIELD_VECTOR_PATH = openApiV2Path(
  "/v2/sessions/current/data/fields/{quantity_id}/samples/vector",
);

export const DATA_OBSERVATION_FRAMES_PATH = openApiV2Path(
  "/v2/sessions/current/data/observation-frames",
);

export const DATA_OBSERVATION_FRAME_PATH = openApiV2Path(
  "/v2/sessions/current/data/observation-frames/{frame_id}",
);

export const DATA_OBSERVATION_FRAME_MAGNETIZATION_PATH = openApiV2Path(
  "/v2/sessions/current/data/observation-frames/{frame_id}/magnetization",
);

export const DIAGNOSTICS_ENGINE_LOG_PATH = openApiV2Path(
  "/v2/sessions/current/diagnostics/engine-log",
);

export const DIAGNOSTICS_CPU_PATH = openApiV2Path(
  "/v2/sessions/current/diagnostics/cpu",
);

export const DIAGNOSTICS_GPU_PATH = openApiV2Path(
  "/v2/sessions/current/diagnostics/gpu",
);

export const DIAGNOSTICS_SOLVER_PROFILE_PATH = openApiV2Path(
  "/v2/sessions/current/diagnostics/solver-profile",
);

export const DIAGNOSTICS_SESSION_ERRORS_PATH = openApiV2Path(
  "/v2/sessions/current/diagnostics/session-errors",
);

export const DIAGNOSTICS_RUN_PERFORMANCE_PATH = openApiV2Path(
  "/v2/sessions/current/diagnostics/performance",
);

export const MESHING_SHARED_DOMAIN_MANIFEST_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/meshes/shared-domain/manifest",
);

export const MESHING_SHARED_DOMAIN_TOPOLOGY_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/meshes/shared-domain/topology",
);

export const MESHING_SHARED_DOMAIN_CROSS_SECTION_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/meshes/shared-domain/cross-section",
);

export const MESHING_SHARED_DOMAIN_CROSS_SECTION_IMAGE_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/meshes/shared-domain/cross-section/image",
);

export const MESHING_SHARED_DOMAIN_CROSS_SECTION_QUALITY_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/meshes/shared-domain/cross-section/quality",
);

export const MESHING_SUMMARY_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/summary",
);

export const MESHING_CAPABILITIES_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/capabilities",
);

export const MESHING_PERIODIC_PAIRS_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/mesh/periodic_pairs.v1",
);

export const MESHING_PERIODIC_PAIRS_BINARY_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/mesh/periodic_pairs.v1.bin",
);

export const MESHING_SEMANTICS_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/semantics",
);

export const MESHING_BUILDS_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/builds",
);

export const MESHING_BUILDS_CURRENT_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/builds/current",
);

/** Pending OpenAPI export: POST cancels the active mesh build for the session. */
export const MESH_BUILD_CURRENT_CANCEL_PATH =
  "/v2/sessions/current/meshing/builds/current/cancel" as const;

export const MESHING_BUILDS_LATEST_SUCCESSFUL_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/builds/latest-successful",
);

export const MESHING_OBJECT_TOPOLOGY_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/meshes/objects/{object_id}/topology",
);

export const MESHING_OBJECT_REPORT_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/meshes/objects/{object_id}/report",
);

export const MESHING_OBJECT_QUALITY_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/meshes/objects/{object_id}/quality",
);

export const MESHING_REGION_QUALITY_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/meshes/regions/{region_id}/quality",
);

export const MESHING_OBJECT_SIZE_FIELD_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/meshes/objects/{object_id}/size-field",
);

export const MESHING_INTERFACE_REPORT_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/meshes/interfaces/{interface_id}/report",
);

export const MESHING_INTERFACE_QUALITY_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/meshes/interfaces/{interface_id}/quality",
);

export const MESHING_UNIVERSE_REPORT_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/meshes/universe/report",
);

export const MESHING_UNIVERSE_QUALITY_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/meshes/universe/quality",
);

export const MESHING_SHARED_DOMAIN_REPORT_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/meshes/shared-domain/report",
);

export const MESHING_SHARED_DOMAIN_QUALITY_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/meshes/shared-domain/quality",
);

export const MESHING_SHARED_DOMAIN_QUALITY_DATA_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/meshes/shared-domain/quality/per-element",
);

export const MESHING_SHARED_DOMAIN_QUALITY_GATES_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/meshes/shared-domain/quality-gates",
);

export const MESHING_CAD_ENTITIES_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/cad-entities.bin",
);

export const MESHING_SHARED_DOMAIN_REALIZED_SIZE_FIELDS_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/meshes/shared-domain/realized-size-fields",
);

export const MESHING_OBJECT_POLICY_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/policies/objects/{object_id}",
);

export const MESHING_INTERFACE_POLICY_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/policies/interfaces/{interface_id}",
);

export const MESHING_AIRBOX_ESTIMATE_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/estimates/airbox",
);

export const MESHING_UNIVERSE_POLICY_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/policies/universe",
);

export const MESHING_SHARED_DOMAIN_POLICY_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/policies/shared-domain",
);

export const MESHING_PART_TOPOLOGY_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/meshes/parts/{part_id}/topology",
);

export const MESHING_HISTOGRAM_BIN_ELEMENTS_PATH = openApiV2Path(
  "/v2/sessions/current/meshing/meshes/{mesh_id}/parts/{part_id}/histogram-bins/{metric}/{bin_index}/elements",
);

export const MODEL_UNIVERSE_PATH = openApiV2Path(
  "/v2/sessions/current/model/universe",
);

export const MODEL_UNIVERSE_FIT_PATH = openApiV2Path(
  "/v2/sessions/current/model/universe/fit",
);

export const MODEL_SCENE_PATH = openApiV2Path(
  "/v2/sessions/current/model/scene",
);

export const MODEL_READINESS_PATH = openApiV2Path(
  "/v2/sessions/current/model/readiness",
);

export const MODEL_FROZEN_SPINS_PATH = openApiV2Path(
  "/v2/sessions/current/model/frozen-spins",
);

export const MODEL_FROZEN_SPIN_PATH = openApiV2Path(
  "/v2/sessions/current/model/frozen-spins/{constraint_id}",
);

export const MODEL_FROZEN_SPINS_PREVIEWS_PATH = openApiV2Path(
  "/v2/sessions/current/model/frozen-spins/previews",
);

export const MODEL_FROZEN_SPINS_PREVIEW_PATH = openApiV2Path(
  "/v2/sessions/current/model/frozen-spins/previews/{preview_id}",
);

export const MODEL_FROZEN_SPINS_PREVIEW_ACTIVATE_PATH = openApiV2Path(
  "/v2/sessions/current/model/frozen-spins/previews/{preview_id}/activate",
);

export const MODEL_PHYSICS_GRAPH_PATH = openApiV2Path(
  "/v2/sessions/current/model/physics-graph",
);

export const MODEL_CURRENT_TRANSPORTS_PATH = openApiV2Path(
  "/v2/sessions/current/model/current-transports",
);

export const MODEL_CURRENT_TRANSPORT_PATH = openApiV2Path(
  "/v2/sessions/current/model/current-transports/{id}",
);

export const MODEL_SPIN_TRANSPORTS_PATH = openApiV2Path(
  "/v2/sessions/current/model/spin-transports",
);

export const MODEL_SPIN_TRANSPORT_PATH = openApiV2Path(
  "/v2/sessions/current/model/spin-transports/{id}",
);

export const MODEL_SPIN_INTERFACES_PATH = openApiV2Path(
  "/v2/sessions/current/model/spin-interfaces",
);

export const MODEL_TRANSPORT_VALIDATION_PATH = openApiV2Path(
  "/v2/sessions/current/model/transport-validation",
);

export const MODEL_SPIN_TORQUES_PATH = openApiV2Path(
  "/v2/sessions/current/model/spin-torques",
);

export const MODEL_SPIN_TORQUE_PATH = openApiV2Path(
  "/v2/sessions/current/model/spin-torques/{id}",
);

export const MODEL_OERSTED_FIELDS_PATH = openApiV2Path(
  "/v2/sessions/current/model/oersted-fields",
);

export const MODEL_OERSTED_FIELD_PATH = openApiV2Path(
  "/v2/sessions/current/model/oersted-fields/{id}",
);

export const MODEL_STUDY_PATH = openApiV2Path(
  "/v2/sessions/current/model/study",
);

export const MODEL_SCRIPT_PATH = openApiV2Path(
  "/v2/sessions/current/model/script",
);

export const MODEL_SCRIPT_ANALYZE_PATH = openApiV2Path(
  "/v2/sessions/current/model/script/analyze",
);

export const MODEL_SCRIPT_APPLY_PATH = openApiV2Path(
  "/v2/sessions/current/model/script/apply",
);

export const MODEL_SCRIPT_BIND_PATH = openApiV2Path(
  "/v2/sessions/current/model/script/bind",
);

export const MODEL_SCRIPT_PATCH_PATH = openApiV2Path(
  "/v2/sessions/current/model/script/patch",
);

export const MODEL_SCRIPT_RESTORE_PATH = openApiV2Path(
  "/v2/sessions/current/model/script/restore",
);

export const MODEL_SCRIPT_SAVE_PATH = openApiV2Path(
  "/v2/sessions/current/model/script/save",
);

export const MODEL_PLANAR_MONITORS_PATH = openApiV2Path(
  "/v2/sessions/current/model/planar-monitors",
);

export const MODEL_PLANAR_MONITOR_PATH = openApiV2Path(
  "/v2/sessions/current/model/planar-monitors/{monitor_id}",
);

export const ANALYSIS_ANALYTIC_REFERENCE_MODELS_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/references/analytic-models",
);

export const ANALYSIS_POSTPROCESSING_DEFINITIONS_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/postprocessing/definitions",
);

export const ANALYSIS_TRAJECTORY_LIST_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/postprocessing/trajectories/list",
);

export const ANALYSIS_TRAJECTORY_INSPECT_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/postprocessing/trajectories/inspect",
);

export const ANALYSIS_TRAJECTORY_RUN_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/postprocessing/trajectories/run",
);

export const ANALYSIS_TRAJECTORY_SCAN_FOLDER_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/postprocessing/trajectories/scan-folder",
);

export const ANALYSIS_TRAJECTORY_FRAME_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/postprocessing/trajectories/frame",
);

export const ANALYSIS_POSTPROCESSING_DEFINITION_PATH = openApiV2Path(
  "/v2/sessions/current/analysis/postprocessing/definitions/{definition_id}",
);

export const MODEL_PLANAR_MONITOR_DUPLICATE_PATH = openApiV2Path(
  "/v2/sessions/current/model/planar-monitors/{monitor_id}/duplicate",
);

export const MODEL_TRANSACTIONS_PATH = openApiV2Path(
  "/v2/sessions/current/model/transactions",
);

export const MODEL_SYNCS_PATH = openApiV2Path(
  "/v2/sessions/current/model/syncs",
);

export const MODEL_OBJECTS_PATH = openApiV2Path(
  "/v2/sessions/current/model/objects",
);

export const MODEL_OBJECT_PATH = openApiV2Path(
  "/v2/sessions/current/model/objects/{object_id}",
);

export const MODEL_OBJECT_REGIONS_PATH = openApiV2Path(
  "/v2/sessions/current/model/objects/{object_id}/regions",
);

export const MODEL_OBJECT_REGIONS_REORDER_PATH = openApiV2Path(
  "/v2/sessions/current/model/objects/{object_id}/regions/reorder",
);

export const MODEL_OBJECT_REGION_PATH = openApiV2Path(
  "/v2/sessions/current/model/objects/{object_id}/regions/{region_id}",
);

export const MODEL_OBJECT_REGION_DUPLICATE_PATH = openApiV2Path(
  "/v2/sessions/current/model/objects/{object_id}/regions/{region_id}/duplicate",
);

export const MODEL_OBJECT_GEOMETRY_PATH = openApiV2Path(
  "/v2/sessions/current/model/objects/{object_id}/geometry",
);

export const MODEL_OBJECT_INTERACTION_PATH = openApiV2Path(
  "/v2/sessions/current/model/objects/{object_id}/interactions/{interaction_kind}",
);

export const MODEL_MATERIAL_PATH = openApiV2Path(
  "/v2/sessions/current/model/materials/{material_id}",
);

export const MODEL_MAGNETIZATION_ASSET_PATH = openApiV2Path(
  "/v2/sessions/current/model/magnetization-assets/{asset_id}",
);

export const MODEL_REGIONS_PATH = openApiV2Path(
  "/v2/sessions/current/model/regions",
);

export const MODEL_REALIZED_REGIONS_PATH = openApiV2Path(
  "/v2/sessions/current/model/realized-regions",
);

export const MODEL_REGION_DIAGNOSTICS_PATH = openApiV2Path(
  "/v2/sessions/current/model/region-diagnostics",
);

export const MODEL_MATERIAL_FIELDS_PATH = openApiV2Path(
  "/v2/sessions/current/model/material-fields",
);

export const MODEL_COUPLINGS_PATH = openApiV2Path(
  "/v2/sessions/current/model/couplings",
);

export const MODEL_COUPLING_PATH = openApiV2Path(
  "/v2/sessions/current/model/couplings/{coupling_id}",
);

export const MODEL_FIELD_DRIVES_PATH = openApiV2Path(
  "/v2/sessions/current/model/field-drives",
);

export const MODEL_FIELD_DRIVE_PATH = openApiV2Path(
  "/v2/sessions/current/model/field-drives/{drive_id}",
);

export const MODEL_MASK_FIELD_DRIVES_PATH = openApiV2Path(
  "/v2/sessions/current/model/mask-field-drives",
);

export const MODEL_MASK_FIELD_DRIVE_PATH = openApiV2Path(
  "/v2/sessions/current/model/mask-field-drives/{drive_id}",
);

export const MODEL_READY_ANTENNAS_PATH = openApiV2Path(
  "/v2/sessions/current/model/ready-antennas",
);

export const MODEL_READY_ANTENNA_TERMS_PATH = openApiV2Path(
  "/v2/sessions/current/model/ready-antennas/terms",
);

export const MODEL_REGION_PATH = openApiV2Path(
  "/v2/sessions/current/model/regions/{region_id}",
);

export const MODEL_GEOMETRY_CAPABILITIES_PATH = openApiV2Path(
  "/v2/sessions/current/model/geometry/capabilities",
);

export const MODEL_GEOMETRY_VALIDATION_PATH = openApiV2Path(
  "/v2/sessions/current/model/geometry/validation",
);

export const MODEL_GEOMETRY_DIAGNOSTICS_PATH = openApiV2Path(
  "/v2/sessions/current/model/geometry/diagnostics",
);

export const MODEL_GEOMETRY_DIAGNOSTIC_PATH = openApiV2Path(
  "/v2/sessions/current/model/geometry/diagnostics/{diagnostic_id}",
);

export const MODEL_GEOMETRY_REALIZATIONS_PATH = openApiV2Path(
  "/v2/sessions/current/model/geometry/realizations",
);

export const MODEL_GEOMETRY_REALIZATION_CURRENT_PATH = openApiV2Path(
  "/v2/sessions/current/model/geometry/realizations/current",
);

export const VISUALIZATION_STATE_PATH = openApiV2Path(
  "/v2/sessions/current/visualization/state",
);

export const VISUALIZATION_DISPLAY_PATH = openApiV2Path(
  "/v2/sessions/current/visualization/display",
);

export const VISUALIZATION_CLIENT_ACKS_PATH = openApiV2Path(
  "/v2/sessions/current/visualization/client-acks",
);

export const VISUALIZATION_MODE_COMPOSITION_ACTIVE_PATH = openApiV2Path(
  "/v2/sessions/current/visualization/mode-compositions/active",
);

export const WORKSPACE_LAYOUT_PATH = openApiV2Path(
  "/v2/sessions/current/workspace/layout",
);

export const WORKSPACE_RIBBON_PATH = openApiV2Path(
  "/v2/sessions/current/workspace/ribbon",
);

export const WORKSPACE_SELECTION_PATH = openApiV2Path(
  "/v2/sessions/current/workspace/selection",
);

export const WORKSPACE_TREE_ACTIVE_NODE_PATH = openApiV2Path(
  "/v2/sessions/current/workspace/tree/active-node",
);

export const SIMULATION_PREPARATION_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/preparation",
);

export const SIMULATION_PREPARATION_MATERIALIZATION_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/preparation/materialization",
);

export const SIMULATION_COMMANDS_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/commands",
);

export const SIMULATION_COMMAND_DETAIL_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/commands/{command_id}",
);

export const SIMULATION_COMMAND_FAILURE_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/commands/{command_id}/failure",
);

export const SIMULATION_CERTIFIED_RELAX_IMPORT_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/certified-relax-handoffs/import",
);

export const SIMULATION_COMMAND_CERTIFIED_RELAX_HANDOFF_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/commands/{command_id}/certified-relax-handoff",
);

export const SIMULATION_COMMAND_CERTIFIED_RELAX_REFERENCE_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/commands/{command_id}/certified-relax-reference",
);

export const SIMULATION_COMMAND_FMR_BAND_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/commands/{command_id}/fmr-band",
);

export const SIMULATION_OBJECT_METRICS_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/objects/{object_id}/metrics",
);

export const SIMULATION_RUN_CURRENT_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/runs/current",
);

export const SIMULATION_STAGE_RECOVERY_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/stage-recovery",
);

export const SIMULATION_STAGE_RECOVERY_RETRY_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/stage-recovery/retry",
);

export const SIMULATION_RUN_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/runs/{run_id}",
);

export const SIMULATION_STAGES_EXECUTION_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/stages/execution",
);

export const SIMULATION_STAGES_RESULTS_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/stages/results",
);

export const SIMULATION_STAGES_RESULTS_SCALARS_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/stages/results/scalars",
);

export const SIMULATION_STAGE_HYSTERESIS_PLAN_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/stages/{stage_id}/hysteresis/plan",
);

export const SIMULATION_STAGE_HYSTERESIS_PROTOCOL_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/stages/{stage_id}/hysteresis/protocol",
);

export const SIMULATION_STAGE_HYSTERESIS_SATURATION_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/stages/{stage_id}/hysteresis/saturation",
);

export const SIMULATION_STAGE_HYSTERESIS_ORIENTATION_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/stages/{stage_id}/hysteresis/orientation",
);

export const SIMULATION_STAGE_HYSTERESIS_SETTLE_PIPELINE_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/stages/{stage_id}/hysteresis/settle-pipeline",
);

export const SIMULATION_STAGE_HYSTERESIS_EXECUTION_TREE_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/stages/{stage_id}/hysteresis/execution-tree",
);

export const SIMULATION_STAGE_HYSTERESIS_PROGRESS_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/stages/{stage_id}/hysteresis/progress",
);

export const SIMULATION_SOLVER_STATUS_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/solver/status",
);

export const SIMULATION_SOLVER_ENERGIES_CURRENT_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/solver/energies/current",
);

export const SIMULATION_SOLVER_ENERGIES_HISTORY_PATH = openApiV2Path(
  "/v2/sessions/current/simulation/solver/energies/history",
);

export const PERSISTENCE_CHECKPOINTS_PATH = openApiV2Path(
  "/v2/sessions/current/persistence/checkpoints",
);

export const PERSISTENCE_CHECKPOINT_PATH = openApiV2Path(
  "/v2/sessions/current/persistence/checkpoints/{checkpoint_id}",
);

export const PERSISTENCE_CHECKPOINT_RESTORE_PATH = openApiV2Path(
  "/v2/sessions/current/persistence/checkpoints/{checkpoint_id}/restore",
);

export const PERSISTENCE_EXPORTS_PATH = openApiV2Path(
  "/v2/sessions/current/persistence/exports",
);

export const PERSISTENCE_FIELD_STATE_EXPORTS_PATH = openApiV2Path(
  "/v2/sessions/current/persistence/field-states/exports",
);

export const PERSISTENCE_FIELD_STATE_IMPORTS_PATH = openApiV2Path(
  "/v2/sessions/current/persistence/field-states/imports",
);

export const PERSISTENCE_FIELD_STATE_IMPORT_INSPECTIONS_PATH = openApiV2Path(
  "/v2/sessions/current/persistence/field-states/imports/inspections",
);

export const PERSISTENCE_IMPORTS_PATH = openApiV2Path(
  "/v2/sessions/current/persistence/imports",
);

export const PERSISTENCE_IMPORT_INSPECTIONS_PATH = openApiV2Path(
  "/v2/persistence/imports/inspections",
);

export const PERSISTENCE_ASSET_IMPORT_PATH = openApiV2Path(
  "/v2/sessions/current/persistence/assets/import",
);

export const PERSISTENCE_PROJECTS_PATH = openApiV2Path(
  "/v2/persistence/projects",
);

export const PERSISTENCE_PROJECT_OPEN_PATH = openApiV2Path(
  "/v2/persistence/projects/open",
);
export const PERSISTENCE_PROJECT_AUTHORING_PATH = openApiV2Path(
  "/v2/persistence/projects/authoring",
);
export const PERSISTENCE_PROJECT_FROM_SCRIPT_PATH = openApiV2Path(
  "/v2/persistence/projects/from-script",
);

export const PROJECT_RUN_INTENT_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/run-intent",
);

export const PROJECT_RUN_ANTENNA_INSPECTIONS_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/runs/{run_id}/antenna-inspections",
);

export const PROJECT_RUN_ANTENNA_INSPECTION_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/runs/{run_id}/antenna-inspections/{step_id}",
);

export const PROJECT_RUN_ANTENNA_INSPECTION_PAYLOAD_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/runs/{run_id}/antenna-inspections/{step_id}/payloads/{payload_kind}",
);

export const PROJECT_RUN_SUBMIT_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/runs",
);

export const PROJECT_BATCHES_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/batches",
);

export const PROJECT_BATCH_CASES_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/batches/{batch_id}/cases",
);

export const PROJECT_BATCH_COMMANDS_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/batches/{batch_id}/commands",
);

export const PROJECT_RUN_MATERIALIZATION_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/runs/{run_id}/materialization",
);

export const PROJECT_RUN_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/runs/{run_id}",
);

// The Study result routes are registered in the API and await managed OpenAPI export.
export const PROJECT_STUDY_RESULTS_PATH = "/v2/persistence/projects/{project_id}/runs/{run_id}/study-results";
export const PROJECT_STUDY_RESULT_STATE_PATH = `${PROJECT_STUDY_RESULTS_PATH}/{artifact_id}` as const;
export const PROJECT_STUDY_RESULT_MAGNETIZATION_PATH = `${PROJECT_STUDY_RESULT_STATE_PATH}/magnetization` as const;
export const PROJECT_STUDY_RESULT_TOPOLOGY_PATH = `${PROJECT_STUDY_RESULT_STATE_PATH}/topology` as const;
export const PROJECT_STUDY_RESULT_SUPPORT_PATH = `${PROJECT_STUDY_RESULT_STATE_PATH}/support` as const;
export const PROJECT_STUDY_RESULT_SCALARS_PATH = `${PROJECT_STUDY_RESULT_STATE_PATH}/scalars` as const;

// Sessionless Analyze Studio data-plane, workspace directory browsing, and sidecar persistence routes.
export const WORKSPACE_BROWSE_PATH = openApiV2Path(
  "/v2/workspace/browse",
);
export const ANALYSIS_SESSIONLESS_TRAJECTORIES_BASE_PATH = "/v2/analysis/postprocessing/trajectories";
export const ANALYSIS_SESSIONLESS_TRAJECTORY_LIST_PATH = openApiV2Path(
  "/v2/analysis/postprocessing/trajectories/list",
);
export const ANALYSIS_SESSIONLESS_TRAJECTORY_INSPECT_PATH = openApiV2Path(
  "/v2/analysis/postprocessing/trajectories/inspect",
);
export const ANALYSIS_SESSIONLESS_TRAJECTORY_RUN_PATH = openApiV2Path(
  "/v2/analysis/postprocessing/trajectories/run",
);
export const ANALYSIS_SESSIONLESS_TRAJECTORY_SCAN_FOLDER_PATH = openApiV2Path(
  "/v2/analysis/postprocessing/trajectories/scan-folder",
);
export const ANALYSIS_SESSIONLESS_TRAJECTORY_FRAME_PATH = openApiV2Path(
  "/v2/analysis/postprocessing/trajectories/frame",
);
export const ANALYSIS_FEM_TRAJECTORY_MODE_PATH = openApiV2Path(
  "/v2/analysis/postprocessing/trajectories/fem-mode",
);
export const ANALYSIS_SESSIONLESS_RUNS_BASE_PATH = "/v2/analysis/runs";
export const ANALYSIS_RUN_RECOVER_MODAL_PUBLICATION_PATH = openApiV2Path(
  "/v2/analysis/runs/{run_id}/recover-modal-publication",
);
export const ANALYSIS_RUN_HYSTERESIS_SUPERVISOR_LOG_PATH = openApiV2Path(
  "/v2/analysis/runs/{run_id}/hysteresis/{stage_id}/supervisor-log",
);
export const ANALYSIS_SIDECAR_PERSISTENCE_PATH = openApiV2Path(
  "/v2/analysis/persistence/sidecar",
);

export const PROJECT_SOLUTION_SET_DISCOVERY_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/runs/{run_id}/solution-sets",
);

export const PROJECT_SOLUTION_SET_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/runs/{run_id}/solution-sets/{solution_set_id}/revisions/{revision}",
);

export const PROJECT_SOLUTION_SET_MEMBERS_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/runs/{run_id}/solution-sets/{solution_set_id}/revisions/{revision}/members",
);

export const PROJECT_SOLUTION_SET_ARTIFACTS_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/runs/{run_id}/solution-sets/{solution_set_id}/revisions/{revision}/members/{member_id}/artifacts",
);

export const PROJECT_MATERIALIZED_DATASET_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/runs/{run_id}/solution-sets/{solution_set_id}/revisions/{revision}/members/{member_id}/artifacts/{artifact_id}/materialized-dataset",
);

export const PROJECT_SOLUTION_SCALAR_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/runs/{run_id}/solution-sets/{solution_set_id}/revisions/{revision}/members/{member_id}/artifacts/{artifact_id}/scalar",
);

export const PROJECT_MATERIALIZED_DATASET_SLICE_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/runs/{run_id}/solution-sets/{solution_set_id}/revisions/{revision}/members/{member_id}/artifacts/{artifact_id}/materialized-dataset/slice",
);

export const PROJECT_SAVED_FIELD_GEOMETRY_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/runs/{run_id}/solution-sets/{solution_set_id}/revisions/{revision}/members/{member_id}/artifacts/{artifact_id}/saved-field-geometry",
);
export const PROJECT_SAVED_FIELD_TOPOLOGY_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/runs/{run_id}/solution-sets/{solution_set_id}/revisions/{revision}/members/{member_id}/artifacts/{artifact_id}/saved-field-geometry/topology",
);
export const PROJECT_SAVED_FIELD_SUPPORT_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/runs/{run_id}/solution-sets/{solution_set_id}/revisions/{revision}/members/{member_id}/artifacts/{artifact_id}/saved-field-geometry/support",
);

export const PROJECT_RUN_TASK_CANCELLATION_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/runs/{run_id}/tasks/{task_id}/cancellation",
);
export const PROJECT_RUN_TASK_RETRY_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/runs/{run_id}/tasks/{task_id}/retry",
);

export const PERSISTENCE_RECOVERY_PATH = openApiV2Path(
  "/v2/sessions/current/persistence/recovery",
);

export const PLATFORM_OUTPUT_STORAGE_PATH = openApiV2Path("/v2/platform/output-storage");

// Workspace database routes (start screen).
export const WORKSPACE_ITEM_PLAYBACK_PATH = openApiV2Path("/v2/workspace/items/{id}/playback");
export const WORKSPACE_ITEM_PLAYBACK_GEOMETRY_PATH = openApiV2Path("/v2/workspace/items/{id}/playback/geometry");
export const WORKSPACE_ITEM_PLAYBACK_FRAME_PATH = openApiV2Path("/v2/workspace/items/{id}/playback/frames/{frame_index}");


export const WORKSPACE_ITEMS_PATH = openApiV2Path("/v2/workspace/items");
export const WORKSPACE_ITEM_PATH = openApiV2Path("/v2/workspace/items/{id}");
export const WORKSPACE_ITEM_THUMBNAIL_PATH = openApiV2Path(
  "/v2/workspace/items/{id}/thumbnail",
);
export const WORKSPACE_ITEM_ARCHIVE_PATH = openApiV2Path(
  "/v2/workspace/items/{id}/archive",
);
export const WORKSPACE_ITEM_PIN_PATH = openApiV2Path("/v2/workspace/items/{id}/pin");
export const WORKSPACE_ITEM_FORGET_PATH = openApiV2Path("/v2/workspace/items/{id}/forget");
export const WORKSPACE_ITEM_HISTORY_PATH = openApiV2Path(
  "/v2/workspace/items/{id}/history",
);
export const WORKSPACE_ITEM_FRAMES_PATH = openApiV2Path(
  "/v2/workspace/items/{id}/frames",
);
export const WORKSPACE_DRAFTS_PATH = openApiV2Path("/v2/workspace/drafts");
export const WORKSPACE_DRAFT_PATH = openApiV2Path("/v2/workspace/drafts/{id}");
export const WORKSPACE_DRAFT_RESTORE_PATH = openApiV2Path(
  "/v2/workspace/drafts/{id}/restore",
);
export const WORKSPACE_ARCHIVED_RESULTS_PATH = openApiV2Path(
  "/v2/workspace/archived-results",
);
export const WORKSPACE_ARCHIVED_RESULT_RESTORE_PATH = openApiV2Path(
  "/v2/workspace/archived-results/{id}/restore",
);
export const WORKSPACE_SETTING_PATH = openApiV2Path("/v2/workspace/settings/{key}");
export const WORKSPACE_LIMITS_PATH = openApiV2Path("/v2/workspace/limits");
export const SESSION_LIMIT_APPROVALS_PATH = openApiV2Path("/v2/sessions/current/workspace/limit-approvals");
export const SESSION_LIMIT_APPROVAL_PATH = openApiV2Path("/v2/sessions/current/workspace/limit-approvals/{id}");
export const WORKSPACE_ROOTS_PATH = openApiV2Path("/v2/workspace/roots");
export const WORKSPACE_SCAN_PATH = openApiV2Path("/v2/workspace/scan");

/** Absolute URL that downloads a result folder as a zip (a navigation, not a fetch). */
export function workspaceItemArchiveUrl(baseUrl: string, id: string): string {
  return `${baseUrl}${WORKSPACE_ITEM_ARCHIVE_PATH.replace("{id}", encodeURIComponent(id))}`;
}

/** Absolute URL of an item's thumbnail, for an <img>; the id is path-encoded. */
export function workspaceItemThumbnailUrl(baseUrl: string, id: string): string {
  return `${baseUrl}${WORKSPACE_ITEM_THUMBNAIL_PATH.replace("{id}", encodeURIComponent(id))}`;
}
export const PLATFORM_COMPUTE_ALLOCATION_PATH = openApiV2Path("/v2/platform/compute/allocations/{allocation_id}");
export const PLATFORM_COMPUTE_QUEUE_PATH = openApiV2Path("/v2/platform/compute/queue");
export const PLATFORM_COMPUTE_PROFILES_PATH = openApiV2Path("/v2/platform/compute/profiles");
export const PLATFORM_COMPUTE_PREVIEW_PATH = openApiV2Path("/v2/platform/compute/preview");
export const PLATFORM_COMPUTE_NODES_PATH = openApiV2Path("/v2/platform/compute/nodes");
export const PLATFORM_COMPUTE_NODE_PATH = openApiV2Path("/v2/platform/compute/nodes/{node_id}");
export const PLATFORM_COMPUTE_NODE_POLICY_PATH = openApiV2Path("/v2/platform/compute/nodes/{node_id}/policy");

export const MODEL_OBJECT_SOURCE_SURFACE_PATH = openApiV2Path(
  "/v2/sessions/current/model/objects/{object_id}/source-surface",
);
export const MODEL_OBJECT_SOURCE_SURFACE_TOPOLOGY_PATH = openApiV2Path(
  "/v2/sessions/current/model/objects/{object_id}/source-surface/topology",
);

export const WORKSPACE_MATERIAL_LIBRARY_PATH = openApiV2Path("/v2/workspace/material-library");
export const WORKSPACE_MATERIAL_LIBRARY_ENTRY_PATH = openApiV2Path("/v2/workspace/material-library/{id}");
export const WORKSPACE_MATERIAL_LIBRARY_VERSIONS_PATH = openApiV2Path("/v2/workspace/material-library/versions");
export const WORKSPACE_MATERIAL_LIBRARY_VERSION_PATH = openApiV2Path("/v2/workspace/material-library/versions/{family}/{version}");
export const WORKSPACE_ANALYTICAL_MODELS_PATH = openApiV2Path("/v2/workspace/analytical-models");
export const WORKSPACE_ANALYTICAL_MODEL_ENTRY_PATH = openApiV2Path("/v2/workspace/analytical-models/{id}");

export const PROJECT_SAVED_PLANAR_META_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/runs/{run_id}/solution-sets/{solution_set_id}/revisions/{revision}/members/{member_id}/artifacts/{artifact_id}/saved-planar/meta",
);

export const PROJECT_SAVED_PLANAR_SCALAR_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/runs/{run_id}/solution-sets/{solution_set_id}/revisions/{revision}/members/{member_id}/artifacts/{artifact_id}/saved-planar/scalar",
);

export const PROJECT_SAVED_PLANAR_VECTORS_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/runs/{run_id}/solution-sets/{solution_set_id}/revisions/{revision}/members/{member_id}/artifacts/{artifact_id}/saved-planar/vectors",
);

export const PROJECT_SAVED_PLANAR_OCCUPANCY_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/runs/{run_id}/solution-sets/{solution_set_id}/revisions/{revision}/members/{member_id}/artifacts/{artifact_id}/saved-planar/occupancy",
);

export const PROJECT_SAVED_PLANAR_PROBE_PATH = openApiV2Path(
  "/v2/persistence/projects/{project_id}/runs/{run_id}/solution-sets/{solution_set_id}/revisions/{revision}/members/{member_id}/artifacts/{artifact_id}/saved-planar/probe",
);

// ── Server filesystem, remote project I/O, and session files ─────────────────

export const FS_ROOTS_PATH = openApiV2Path("/v2/fs/roots");
export const FS_BROWSE_PATH = openApiV2Path("/v2/fs/browse");
export const FS_MKDIR_PATH = openApiV2Path("/v2/fs/mkdir");
export const FS_RENAME_PATH = openApiV2Path("/v2/fs/rename");
export const FS_ENTRY_PATH = openApiV2Path("/v2/fs/entry");
export const FS_READ_PATH = openApiV2Path("/v2/fs/read");
export const FS_DOWNLOAD_PATH = openApiV2Path("/v2/fs/download");
export const FS_UPLOAD_PATH = openApiV2Path("/v2/fs/upload");

export const WORKSPACE_ITEM_CONTENT_PATH = openApiV2Path(
  "/v2/workspace/items/{id}/content",
);
export const WORKSPACE_ITEM_DOWNLOAD_PATH = openApiV2Path(
  "/v2/workspace/items/{id}/download",
);

export const PERSISTENCE_PROJECT_OPEN_PATH_PATH = openApiV2Path(
  "/v2/persistence/projects/open-path",
);
export const PERSISTENCE_PROJECT_SAVE_PATH = openApiV2Path(
  "/v2/persistence/projects/save",
);
export const PERSISTENCE_PROJECT_RECORD_OUTCOME_PATH = openApiV2Path(
  "/v2/persistence/projects/record-outcome",
);
export const PERSISTENCE_PROJECT_UPLOAD_PATH = openApiV2Path(
  "/v2/persistence/projects/upload",
);
export const PERSISTENCE_PROJECT_DOWNLOAD_PATH = openApiV2Path(
  "/v2/persistence/projects/download",
);

export const PERSISTENCE_IMPORTS_UPLOAD_PATH = openApiV2Path(
  "/v2/persistence/imports/upload",
);
export const PERSISTENCE_IMPORT_INSPECTIONS_FROM_PATH_PATH = openApiV2Path(
  "/v2/persistence/imports/inspections/from-path",
);
export const PERSISTENCE_IMPORTS_FROM_PATH_PATH = openApiV2Path(
  "/v2/sessions/current/persistence/imports/from-path",
);
export const PERSISTENCE_ASSET_IMPORT_FROM_SESSION_PATH = openApiV2Path(
  "/v2/sessions/current/persistence/assets/import-from-session",
);

export const SESSION_FILES_PATH = openApiV2Path("/v2/sessions/current/files");
export const SESSION_FILES_UPLOAD_PATH = openApiV2Path(
  "/v2/sessions/current/files/upload",
);
export const SESSION_FILES_MKDIR_PATH = openApiV2Path(
  "/v2/sessions/current/files/mkdir",
);
export const SESSION_FILES_RENAME_PATH = openApiV2Path(
  "/v2/sessions/current/files/rename",
);
export const SESSION_FILES_DOWNLOAD_PATH = openApiV2Path(
  "/v2/sessions/current/files/download",
);
export const SESSION_FILES_READ_PATH = openApiV2Path(
  "/v2/sessions/current/files/read",
);

export const MODEL_SCRIPT_SAVE_AS_PATH = openApiV2Path(
  "/v2/sessions/current/model/script/save-as",
);
export const DATA_ARTIFACT_CONTENT_PATH = openApiV2Path(
  "/v2/sessions/current/data/artifacts/content",
);

// ── Magnetic Textures (live monitors, batch jobs, spectroscopy) & PPTX reports ─
// Registered in fullmag-api v2 and awaiting managed OpenAPI codegen export.
export const SESSION_TEXTURES_STATUS_PATH =
  "/v2/sessions/current/analysis/textures" as const;
export const SESSION_TEXTURES_SUBSCRIPTIONS_PATH =
  "/v2/sessions/current/analysis/textures/subscriptions" as const;
export const SESSION_TEXTURES_SUBSCRIPTION_PATH =
  "/v2/sessions/current/analysis/textures/subscriptions/{subscription_id}" as const;
export const SESSION_TEXTURES_FRAME_PATH =
  "/v2/sessions/current/analysis/textures/{monitor_id}/frames/{frame_id}" as const;

export const ANALYSIS_TEXTURES_JOBS_PATH =
  "/v2/analysis/textures/jobs" as const;
export const ANALYSIS_TEXTURES_JOB_PATH =
  "/v2/analysis/textures/jobs/{job_id}" as const;
export const ANALYSIS_TEXTURES_JOB_CANCEL_PATH =
  "/v2/analysis/textures/jobs/{job_id}/cancel" as const;
export const ANALYSIS_TEXTURES_RESULT_PATH =
  "/v2/analysis/textures/results/{result_id}" as const;
export const ANALYSIS_TEXTURES_RESULT_TRACKS_PATH =
  "/v2/analysis/textures/results/{result_id}/tracks" as const;
export const ANALYSIS_TEXTURES_RESULT_EVENTS_PATH =
  "/v2/analysis/textures/results/{result_id}/events" as const;
export const ANALYSIS_TEXTURES_RESULT_BLOCK_PATH =
  "/v2/analysis/textures/results/{result_id}/blocks/{block_id}" as const;

export const ANALYSIS_REPORTS_PPTX_PATH =
  "/v2/analysis/reports/pptx" as const;
export const ANALYSIS_REPORT_PPTX_DOWNLOAD_PATH =
  "/v2/analysis/reports/pptx/{report_id}" as const;
