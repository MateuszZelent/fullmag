/**
 * Control Room API client, client-side pure TypeScript preview/fallback transform engine,
 * and reproducible Python (`zarr`/`h5py`) script generator for Time-Domain Zarr/HDF5
 * Trajectory Postprocessing.
 *
 * Wire schemas match `crates/fullmag-api/src/schemas/trajectory_postprocessing.rs` 1:1.
 * Transport wraps Control Room's generated OpenAPI v2 transport (`createOpenApiV2Transport`)
 * and path constants derived from `ANALYSIS_POSTPROCESSING_DEFINITIONS_PATH` to stay strictly
 * compliant with `scripts/check-api-hygiene.mjs`.
 */

import { API_INSTANCE_HEADER } from "@/kernel/api/apiInstancePin";
import {
  ANALYSIS_POSTPROCESSING_DEFINITIONS_PATH,
  ANALYSIS_SESSIONLESS_RUNS_BASE_PATH,
  ANALYSIS_SESSIONLESS_TRAJECTORIES_BASE_PATH,
  ANALYSIS_SIDECAR_PERSISTENCE_PATH,
  WORKSPACE_BROWSE_PATH,
} from "@/kernel/api/apiPaths";
import { resolveControlRoomApiBase } from "@/kernel/api/apiRuntimeTarget";
import type {
  AnalysisResultDatasetCatalogResource,
  TableListResource,
  TableRowsResource,
} from "@/kernel/api/apiTypes";
import { decodeFieldVector } from "@/kernel/api/codecs/fieldVectorCodec";
import { decodeTopology } from "@/kernel/api/codecs/topologyCodec";
import type { DecodedFieldVector, DecodedTopology } from "@/kernel/api/codecs/types";
import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import {
  createOpenApiV2Transport,
  type OpenApiV2Transport,
  type OpenApiV2TransportOptions,
} from "@/kernel/api/generated/openapi-v2-client";
import {
  DEFAULT_PERMALLOY_PARAMS,
  evalKalinikosSlavinFreqGHz,
  type MagnonicsMaterialParams,
} from "./magnonicsPhysics";

// ============================================================================
// 1. CANONICAL WIRE TYPES (1:1 parity with Rust schemas/trajectory_postprocessing.rs)
// ============================================================================

export type TrajectoryFormat = "zarr_v2" | "zarr_v3" | "zarr_zip" | "hdf5";

export interface TrajectoryFileSummary {
  path: string;
  name: string;
  format: TrajectoryFormat;
  size_bytes: number;
  source: string;
  modified_unix_ms?: number;
}

export interface TrajectoryListResponse {
  trajectories: TrajectoryFileSummary[];
  scanned_roots?: string[];
}

export interface TrajectoryInspectRequest {
  path: string;
  array_name?: string | null;
}

export interface TrajectoryArrayInfo {
  name: string;
  shape: number[];
  chunks: number[];
  dtype: string;
  size_bytes: number;
}

export interface TrajectoryInspectResponse {
  format: TrajectoryFormat;
  path: string;
  selected_array: string;
  arrays: TrajectoryArrayInfo[];
  dt_s: number;
  uniform_sampling: boolean;
  nyquist_hz: number;
  k_max_rad_per_m: number;
  cell_size_m: [number, number, number];
  time_s_preview: number[];
  mean_m_preview: [number[], number[], number[]];
}

export type TrajectoryBaseline = "initial" | "mean" | "raw";
export type TrajectoryWindow = "hann" | "blackman_harris" | "kaiser" | "rect";
export type TrajectoryComponent = "mx" | "my" | "mz" | "transverse";
export type TrajectoryOperation =
  | "temporal_fft"
  | "dispersion_1d"
  | "dispersion_3d"
  | "stft"
  | "core_tracking";

export interface TrajectoryPipelineSpec {
  path: string;
  array_name?: string | null;
  t_start_s?: number | null;
  t_end_s?: number | null;
  baseline: TrajectoryBaseline;
  roi_crop_absorber: boolean;
  /** Optional explicit 2D spatial ROI crop box `[x0, x1, y0, y1]` (cell indices, end-exclusive). */
  roi_box?: [number, number, number, number] | null;
  window: TrajectoryWindow;
  zero_pad_factor: 1 | 2 | 4;
  component: TrajectoryComponent;
  operation: TrajectoryOperation;
  axis_angle_deg?: number | null;
  focus_frequency_hz?: number | null;
  persist_to_results: boolean;
  stft_window_samples?: number | null;
  stft_hop_samples?: number | null;
  absorber_margin_cells?: number | null;
}

export interface TrajectorySpectralPeak {
  frequency_hz: number;
  power: number;
  fwhm_hz?: number;
  q_factor?: number;
}

export interface TrajectoryHeatmap2D {
  /** Row-major flattened values of length `shape[0] * shape[1]`. */
  values: number[];
  /** `[rows, cols]`. */
  shape: [number, number];
}

export interface TrajectorySurface3D {
  /** Row-major flattened ridge frequencies in Hz of length `shape[0] * shape[1]`. */
  values: number[];
  /** `[nk1, nk2]`. */
  shape: [number, number];
  /** Row-major iso-frequency contour slice `S(k1, k2, focus_frequency_hz)`. */
  ifc_slice_values?: number[];
  focus_frequency_hz: number;
}

export interface TrajectoryModeSlice2D {
  /** Row-major `ny * nx` (index `y * nx + x`) amplitude `|m_tilde(x, y, f0)|`. */
  amplitude: number[];
  /** Row-major `ny * nx` (index `y * nx + x`) phase `arg(m_tilde(x, y, f0))` in radians `[-pi, pi]`. */
  phase: number[];
  nx: number;
  ny: number;
  focus_frequency_hz: number;
}

export interface TrajectoryCoreTrajectory {
  t_s: number[];
  x_m: number[];
  y_m: number[];
  topological_charge: number[];
  gyrotropic_frequency_hz?: number;
}

export interface TrajectoryPostprocessResult {
  cache_key: string;
  cached: boolean;
  operation: TrajectoryOperation;
  frequencies_hz: number[];
  psd: number[];
  chi_real: number[];
  chi_imag: number[];
  peaks: TrajectorySpectralPeak[];
  k_axis_rad_per_m: number[];
  k2_axis_rad_per_m: number[];
  heatmap_2d?: TrajectoryHeatmap2D;
  surface_3d_freq_hz?: TrajectorySurface3D;
  mode_slice_2d?: TrajectoryModeSlice2D;
  stft_times_s: number[];
  core_trajectory?: TrajectoryCoreTrajectory;
  python_script: string;
  persisted_artifact_path?: string;
}

export type WorkspaceBrowseEntryKind = "dir" | "zarr" | "hdf5" | "run_dir" | "file";

export interface WorkspaceBrowseEntry {
  name: string;
  path: string;
  kind: WorkspaceBrowseEntryKind;
  size_bytes?: number | null;
  readable: boolean;
}

export interface WorkspaceBrowseResponse {
  current_path: string;
  parent_path?: string | null;
  entries: WorkspaceBrowseEntry[];
}

export interface TrajectoryFolderScanRequest {
  folder_path: string;
  recursive?: boolean;
  glob?: string | null;
}

export interface DetectedSweepParameter {
  name: string;
  unit: string;
  source: string;
  values: number[];
  labels?: string[];
}

export type FolderScanMemberKind = "trajectory" | "run_dir";

export interface FolderScanMember {
  path: string;
  name: string;
  kind: FolderScanMemberKind;
  format?: TrajectoryFormat | null;
  size_bytes: number;
  modified_unix_ms?: number | null;
  sweep_value?: number | null;
  sweep_label?: string | null;
  discretization?: string | null;
}

export interface TrajectoryFolderScanResponse {
  root_path: string;
  members: FolderScanMember[];
  detected_sweep?: DetectedSweepParameter | null;
  warnings: string[];
}

export interface SavedAnalysisRecordDto {
  record_id: string;
  kind: "postprocess-recipe" | "pinned-view" | "reference-overlay" | string;
  source_id: string;
  module_id: string;
  label: string;
  schema_version: string;
  payload: Record<string, unknown>;
  updated_at_iso: string;
}

export interface AnalysisSidecarDocument {
  schema_version: string;
  records: SavedAnalysisRecordDto[];
}

export interface RunScopedDatasetsQuery {
  folder_path?: string;
  project_id?: string;
  limit?: number;
  cursor?: string;
}

export type RunScopedHysteresisEndpoint =
  | "points"
  | "metrics"
  | "branches"
  | "minor-loops"
  | "step";

export interface RunScopedHysteresisRequest {
  runId: string;
  stageId: string;
  endpoint: RunScopedHysteresisEndpoint;
  pointId?: string | number;
  folderPath?: string;
  projectId?: string;
}

export interface RunScopedVectorFieldRequest {
  runId: string;
  quantityId: string;
  folderPath?: string;
  projectId?: string;
  stageId?: string;
  snapshotId?: string;
  component?: string;
  view?: string;
  phaseRad?: number;
  scopeKind?: string;
  scopeId?: string;
  artifactGenerationId?: string;
  /** When true (default), decodes binary FMVP buffer via `decodeFieldVector`. */
  decode?: boolean;
}

export interface RunScopedVectorFieldResponse {
  buffer: ArrayBuffer;
  decoded?: DecodedFieldVector;
  headers: Record<string, string>;
}

export interface RunScopedMeshRequest {
  runId: string;
  quantityId: string;
  folderPath?: string;
  projectId?: string;
  stageId?: string;
  snapshotId?: string;
  scopeKind?: string;
  scopeId?: string;
  artifactGenerationId?: string;
  /** When true (default), decodes binary FMMT buffer via `decodeTopology`. */
  decode?: boolean;
}

export interface RunScopedMeshResponse {
  buffer: ArrayBuffer;
  decoded?: DecodedTopology;
  headers: Record<string, string>;
}

export interface TrajectoryFrameRequest {
  path: string;
  array_name?: string | null;
  frame_index: number;
  max_cells?: number;
}

export interface TrajectoryFrameResponse {
  format: TrajectoryFormat;
  path: string;
  selected_array: string;
  frame_index: number;
  total_frames: number;
  time_s: number;
  dt_s: number;
  grid_shape: [number, number, number];
  source_grid_shape: [number, number, number];
  cell_size_m: [number, number, number];
  mean_m: [number, number, number];
  /** Interleaved `[mx, my, mz, ...]` in canonical z-major order `((iz * ny + iy) * nx + ix) * 3`. */
  vectors: number[];
}

export interface RunScopedTablesQuery {
  folder_path?: string;
  project_id?: string;
}

export interface RunScopedTableRowsQuery {
  folder_path?: string;
  project_id?: string;
  columns?: string;
  from_t?: number;
  to_t?: number;
  limit?: number;
  target_points?: number;
}

// ============================================================================
// 2. CONTROL ROOM API TRANSPORT WRAPPER (API-HYGIENE COMPLIANT)
// ============================================================================

const POSTPROCESSING_BASE_PATH = ANALYSIS_POSTPROCESSING_DEFINITIONS_PATH.replace(
  /\/definitions$/,
  "",
);

export const TRAJECTORY_POSTPROCESSING_PATHS = {
  list: `${POSTPROCESSING_BASE_PATH}/trajectories/list`,
  inspect: `${POSTPROCESSING_BASE_PATH}/trajectories/inspect`,
  run: `${POSTPROCESSING_BASE_PATH}/trajectories/run`,
  scanFolder: `${POSTPROCESSING_BASE_PATH}/trajectories/scan-folder`,
  frame: `${POSTPROCESSING_BASE_PATH}/trajectories/frame`,
} as const;

export const ANALYSIS_SESSIONLESS_PATHS = {
  workspaceBrowse: WORKSPACE_BROWSE_PATH,
  trajectoriesList: `${ANALYSIS_SESSIONLESS_TRAJECTORIES_BASE_PATH}/list`,
  trajectoriesInspect: `${ANALYSIS_SESSIONLESS_TRAJECTORIES_BASE_PATH}/inspect`,
  trajectoriesRun: `${ANALYSIS_SESSIONLESS_TRAJECTORIES_BASE_PATH}/run`,
  trajectoriesScanFolder: `${ANALYSIS_SESSIONLESS_TRAJECTORIES_BASE_PATH}/scan-folder`,
  trajectoriesFrame: `${ANALYSIS_SESSIONLESS_TRAJECTORIES_BASE_PATH}/frame`,
  runsBase: ANALYSIS_SESSIONLESS_RUNS_BASE_PATH,
  sidecarPersistence: ANALYSIS_SIDECAR_PERSISTENCE_PATH,
} as const;

export type TrajectoryQueryParams = Record<
  string,
  string | number | boolean | undefined | null
>;

export interface TrajectoryApiTransport {
  requestJson<TResponse, TBody = unknown>(
    path: string,
    options: {
      method: "GET" | "POST" | "PUT" | "DELETE";
      body?: TBody;
      query?: TrajectoryQueryParams;
      signal?: AbortSignal;
    },
  ): Promise<TResponse>;
  requestBinary?(
    path: string,
    options: {
      method: "GET";
      query?: TrajectoryQueryParams;
      signal?: AbortSignal;
    },
  ): Promise<{ buffer: ArrayBuffer; headers: Record<string, string> }>;
}

export interface ControlRoomApiTargetLike {
  getBaseUrl(): string;
  getExpectedApiInstance(): string | null;
}

export interface TrajectoryPostprocessingClientOptions {
  /** Optional explicit transport override (e.g. for unit tests or custom middleware). */
  transport?: TrajectoryApiTransport;
  /** Optional ControlRoomApi instance to inherit baseUrl and API instance pin header. */
  api?: ControlRoomApiTargetLike;
  /** Explicit API base URL (defaults to `api.getBaseUrl()` or `resolveControlRoomApiBase()`). */
  baseUrl?: string;
  /** Optional custom fetch implementation passed into `createOpenApiV2Transport`. */
  fetchImpl?: NonNullable<OpenApiV2TransportOptions>["fetch"];
  /** When true, routes trajectory list/inspect/run directly to sessionless `/v2/analysis/...` paths. */
  sessionless?: boolean;
  /** When true, falls back to local TS preview engine if the backend endpoint is unavailable (default false). */
  fallbackToLocal?: boolean;
}

export interface TrajectoryRequestOptions {
  signal?: AbortSignal;
  /** Optional local signal input used when `fallbackToLocal` triggers. */
  localInput?: LocalTrajectorySignalInput;
}

export interface TrajectoryPostprocessingClient {
  listTrajectories(options?: TrajectoryRequestOptions): Promise<TrajectoryListResponse>;
  inspectTrajectory(
    request: TrajectoryInspectRequest,
    options?: TrajectoryRequestOptions,
  ): Promise<TrajectoryInspectResponse>;
  runTrajectoryPipeline(
    spec: TrajectoryPipelineSpec,
    options?: TrajectoryRequestOptions,
  ): Promise<TrajectoryPostprocessResult>;
  scanTrajectoryFolder(
    request: TrajectoryFolderScanRequest,
    options?: TrajectoryRequestOptions,
  ): Promise<TrajectoryFolderScanResponse>;
  browseWorkspaceDirectory(
    path?: string | null,
    options?: TrajectoryRequestOptions,
  ): Promise<WorkspaceBrowseResponse>;
  getAnalysisSidecar(
    folderPath: string,
    options?: TrajectoryRequestOptions,
  ): Promise<AnalysisSidecarDocument>;
  putAnalysisSidecar(
    folderPath: string,
    document: AnalysisSidecarDocument,
    options?: TrajectoryRequestOptions,
  ): Promise<AnalysisSidecarDocument>;
  fetchRunScopedDatasets(
    runId: string,
    query?: RunScopedDatasetsQuery,
    options?: TrajectoryRequestOptions,
  ): Promise<AnalysisResultDatasetCatalogResource>;
  fetchRunScopedHysteresis<TResponse = unknown>(
    request: RunScopedHysteresisRequest,
    options?: TrajectoryRequestOptions,
  ): Promise<TResponse>;
  fetchRunScopedVectorField(
    request: RunScopedVectorFieldRequest,
    options?: TrajectoryRequestOptions,
  ): Promise<RunScopedVectorFieldResponse>;
  fetchRunScopedMesh(
    request: RunScopedMeshRequest,
    options?: TrajectoryRequestOptions,
  ): Promise<RunScopedMeshResponse>;
  fetchTrajectoryFrame(
    request: TrajectoryFrameRequest,
    options?: TrajectoryRequestOptions,
  ): Promise<TrajectoryFrameResponse>;
  listRunScopedTables(
    runId: string,
    query?: RunScopedTablesQuery,
    options?: TrajectoryRequestOptions,
  ): Promise<TableListResource>;
  fetchRunScopedTableRows(
    runId: string,
    tableId: string,
    query?: RunScopedTableRowsQuery,
    options?: TrajectoryRequestOptions,
  ): Promise<TableRowsResource>;
}

function cleanQuery(query?: TrajectoryQueryParams): Record<string, string | number | boolean> | undefined {
  if (!query) return undefined;
  const cleaned: Record<string, string | number | boolean> = {};
  for (const [key, value] of Object.entries(query)) {
    if (value !== undefined && value !== null) {
      cleaned[key] = value;
    }
  }
  return Object.keys(cleaned).length > 0 ? cleaned : undefined;
}

function headersToRecord(headers: Headers): Record<string, string> {
  const out: Record<string, string> = {};
  headers.forEach((value, key) => {
    out[key.toLowerCase()] = value;
  });
  return out;
}

function parseTransportError(error: unknown, status: number, requestId: string | null): ControlRoomApiError {
  if (error && typeof error === "object") {
    const rec = error as Record<string, unknown>;
    const msg =
      typeof rec.message === "string"
        ? rec.message
        : typeof rec.error === "string"
          ? rec.error
          : `Trajectory postprocessing request failed with status ${status}`;
    const code = typeof rec.code === "string" ? rec.code : null;
    return new ControlRoomApiError(msg, status, requestId, code);
  }
  if (typeof error === "string" && error.trim().length > 0) {
    return new ControlRoomApiError(error, status, requestId);
  }
  return new ControlRoomApiError(
    `Trajectory postprocessing request failed with status ${status}`,
    status,
    requestId,
  );
}

function createOpenApiTrajectoryTransport(
  options: TrajectoryPostprocessingClientOptions,
): TrajectoryApiTransport {
  const baseUrl = (
    options.baseUrl ??
    options.api?.getBaseUrl() ??
    resolveControlRoomApiBase()
  ).replace(/\/+$/, "");
  const expectedApiInstance = options.api?.getExpectedApiInstance() ?? null;
  const headers: Record<string, string> = {};
  if (expectedApiInstance) {
    headers[API_INSTANCE_HEADER] = expectedApiInstance;
  }

  const transport: OpenApiV2Transport = createOpenApiV2Transport({
    baseUrl,
    ...(options.fetchImpl ? { fetch: options.fetchImpl } : {}),
    ...(Object.keys(headers).length > 0 ? { headers } : {}),
  });

  return {
    async requestJson<TResponse, TBody = unknown>(
      path: string,
      reqOptions: {
        method: "GET" | "POST" | "PUT" | "DELETE";
        body?: TBody;
        query?: TrajectoryQueryParams;
        signal?: AbortSignal;
      },
    ): Promise<TResponse> {
      const query = cleanQuery(reqOptions.query);
      const commonInit = {
        ...(query ? { params: { query } } : {}),
        ...(reqOptions.signal ? { signal: reqOptions.signal } : {}),
      };
      const result =
        reqOptions.method === "GET"
          ? await transport.GET(path as never, commonInit as never)
          : reqOptions.method === "POST"
            ? await transport.POST(path as never, {
                body: reqOptions.body as never,
                ...commonInit,
              } as never)
            : reqOptions.method === "PUT"
              ? await transport.PUT(path as never, {
                  body: reqOptions.body as never,
                  ...commonInit,
                } as never)
              : await transport.DELETE(path as never, {
                  ...(reqOptions.body !== undefined ? { body: reqOptions.body as never } : {}),
                  ...commonInit,
                } as never);

      const response = (result as { response?: Response }).response;
      if (!response) {
        throw new ControlRoomApiError("Trajectory API transport returned no response", 0);
      }
      if (!response.ok) {
        throw parseTransportError(
          (result as { error?: unknown }).error,
          response.status,
          response.headers.get("x-request-id"),
        );
      }
      return (result as { data: TResponse }).data;
    },

    async requestBinary(
      path: string,
      reqOptions: {
        method: "GET";
        query?: TrajectoryQueryParams;
        signal?: AbortSignal;
      },
    ): Promise<{ buffer: ArrayBuffer; headers: Record<string, string> }> {
      const query = cleanQuery(reqOptions.query);
      const result = await transport.GET(path as never, {
        parseAs: "arrayBuffer",
        ...(query ? { params: { query } } : {}),
        ...(reqOptions.signal ? { signal: reqOptions.signal } : {}),
      } as never);

      const response = (result as { response?: Response }).response;
      if (!response) {
        throw new ControlRoomApiError("Analysis binary API transport returned no response", 0);
      }
      if (!response.ok) {
        throw parseTransportError(
          (result as { error?: unknown }).error,
          response.status,
          response.headers.get("x-request-id"),
        );
      }
      const data = (result as { data?: unknown }).data;
      const buffer =
        data instanceof ArrayBuffer
          ? data
          : ArrayBuffer.isView(data)
            ? (data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength) as ArrayBuffer)
            : await response.arrayBuffer();
      return {
        buffer,
        headers: headersToRecord(response.headers),
      };
    },
  };
}

function isFallbackEligibleError(error: unknown): boolean {
  if (error instanceof ControlRoomApiError) {
    return error.status === 0 || error.status === 404 || error.status === 501 || error.status >= 502;
  }
  return true;
}

function isSessionlessRetryEligibleError(error: unknown): boolean {
  if (error instanceof ControlRoomApiError) {
    return error.status === 404 || error.status === 409 || error.status === 412;
  }
  return false;
}

function buildRunScopedDatasetsPath(runId: string): string {
  return `${ANALYSIS_SESSIONLESS_PATHS.runsBase}/${encodeURIComponent(runId)}/datasets`;
}

function buildRunScopedHysteresisPath(request: RunScopedHysteresisRequest): string {
  const runSeg = encodeURIComponent(request.runId);
  const stageSeg = encodeURIComponent(request.stageId);
  const suffix =
    request.endpoint === "step"
      ? `steps/${encodeURIComponent(String(request.pointId ?? 0))}`
      : request.endpoint;
  return `${ANALYSIS_SESSIONLESS_PATHS.runsBase}/${runSeg}/hysteresis/${stageSeg}/${suffix}`;
}

function buildRunScopedVectorFieldPath(runId: string, quantityId: string): string {
  return `${ANALYSIS_SESSIONLESS_PATHS.runsBase}/${encodeURIComponent(runId)}/fields/${encodeURIComponent(quantityId)}/samples/vector`;
}

function buildRunScopedMeshPath(runId: string, quantityId: string): string {
  return `${ANALYSIS_SESSIONLESS_PATHS.runsBase}/${encodeURIComponent(runId)}/fields/${encodeURIComponent(quantityId)}/mesh`;
}

function buildRunScopedTablesPath(runId: string): string {
  return `${ANALYSIS_SESSIONLESS_PATHS.runsBase}/${encodeURIComponent(runId)}/tables`;
}

function buildRunScopedTableRowsPath(runId: string, tableId: string): string {
  return `${ANALYSIS_SESSIONLESS_PATHS.runsBase}/${encodeURIComponent(runId)}/tables/${encodeURIComponent(tableId)}/rows`;
}

export function createTrajectoryPostprocessingClient(
  options: TrajectoryPostprocessingClientOptions = {},
): TrajectoryPostprocessingClient {
  const transport = options.transport ?? createOpenApiTrajectoryTransport(options);
  const allowFallback = options.fallbackToLocal === true;
  const preferSessionless = options.sessionless === true;

  async function requestWithSessionlessFallback<TResponse, TBody = unknown>(
    sessionPath: string,
    sessionlessPath: string,
    reqOptions: { method: "GET" | "POST"; body?: TBody; signal?: AbortSignal },
  ): Promise<TResponse> {
    if (preferSessionless) {
      return transport.requestJson<TResponse, TBody>(sessionlessPath, reqOptions);
    }
    try {
      return await transport.requestJson<TResponse, TBody>(sessionPath, reqOptions);
    } catch (error) {
      if (isSessionlessRetryEligibleError(error)) {
        return transport.requestJson<TResponse, TBody>(sessionlessPath, reqOptions);
      }
      throw error;
    }
  }

  return {
    async listTrajectories(reqOptions?: TrajectoryRequestOptions): Promise<TrajectoryListResponse> {
      try {
        return await requestWithSessionlessFallback<TrajectoryListResponse>(
          TRAJECTORY_POSTPROCESSING_PATHS.list,
          ANALYSIS_SESSIONLESS_PATHS.trajectoriesList,
          { method: "GET", signal: reqOptions?.signal },
        );
      } catch (error) {
        if (allowFallback && isFallbackEligibleError(error)) {
          return { trajectories: [], scanned_roots: [] };
        }
        throw error;
      }
    },

    async inspectTrajectory(
      request: TrajectoryInspectRequest,
      reqOptions?: TrajectoryRequestOptions,
    ): Promise<TrajectoryInspectResponse> {
      try {
        return await requestWithSessionlessFallback<TrajectoryInspectResponse, TrajectoryInspectRequest>(
          TRAJECTORY_POSTPROCESSING_PATHS.inspect,
          ANALYSIS_SESSIONLESS_PATHS.trajectoriesInspect,
          { method: "POST", body: request, signal: reqOptions?.signal },
        );
      } catch (error) {
        if (allowFallback && isFallbackEligibleError(error)) {
          return buildLocalTrajectoryInspectPreview(request, reqOptions?.localInput);
        }
        throw error;
      }
    },

    async runTrajectoryPipeline(
      spec: TrajectoryPipelineSpec,
      reqOptions?: TrajectoryRequestOptions,
    ): Promise<TrajectoryPostprocessResult> {
      try {
        return await requestWithSessionlessFallback<TrajectoryPostprocessResult, TrajectoryPipelineSpec>(
          TRAJECTORY_POSTPROCESSING_PATHS.run,
          ANALYSIS_SESSIONLESS_PATHS.trajectoriesRun,
          { method: "POST", body: spec, signal: reqOptions?.signal },
        );
      } catch (error) {
        if (allowFallback && isFallbackEligibleError(error)) {
          return runLocalTrajectoryTransform(spec, reqOptions?.localInput);
        }
        throw error;
      }
    },

    async scanTrajectoryFolder(
      request: TrajectoryFolderScanRequest,
      reqOptions?: TrajectoryRequestOptions,
    ): Promise<TrajectoryFolderScanResponse> {
      return transport.requestJson<TrajectoryFolderScanResponse, TrajectoryFolderScanRequest>(
        ANALYSIS_SESSIONLESS_PATHS.trajectoriesScanFolder,
        { method: "POST", body: request, signal: reqOptions?.signal },
      );
    },

    async browseWorkspaceDirectory(
      path?: string | null,
      reqOptions?: TrajectoryRequestOptions,
    ): Promise<WorkspaceBrowseResponse> {
      return transport.requestJson<WorkspaceBrowseResponse>(
        ANALYSIS_SESSIONLESS_PATHS.workspaceBrowse,
        {
          method: "GET",
          query: path != null && path.length > 0 ? { path } : undefined,
          signal: reqOptions?.signal,
        },
      );
    },

    async getAnalysisSidecar(
      folderPath: string,
      reqOptions?: TrajectoryRequestOptions,
    ): Promise<AnalysisSidecarDocument> {
      return transport.requestJson<AnalysisSidecarDocument>(
        ANALYSIS_SESSIONLESS_PATHS.sidecarPersistence,
        {
          method: "GET",
          query: { folder_path: folderPath },
          signal: reqOptions?.signal,
        },
      );
    },

    async putAnalysisSidecar(
      folderPath: string,
      document: AnalysisSidecarDocument,
      reqOptions?: TrajectoryRequestOptions,
    ): Promise<AnalysisSidecarDocument> {
      return transport.requestJson<AnalysisSidecarDocument, AnalysisSidecarDocument>(
        ANALYSIS_SESSIONLESS_PATHS.sidecarPersistence,
        {
          method: "PUT",
          query: { folder_path: folderPath },
          body: document,
          signal: reqOptions?.signal,
        },
      );
    },

    async fetchRunScopedDatasets(
      runId: string,
      query?: RunScopedDatasetsQuery,
      reqOptions?: TrajectoryRequestOptions,
    ): Promise<AnalysisResultDatasetCatalogResource> {
      return transport.requestJson<AnalysisResultDatasetCatalogResource>(
        buildRunScopedDatasetsPath(runId),
        {
          method: "GET",
          query: query
            ? {
                folder_path: query.folder_path,
                project_id: query.project_id,
                limit: query.limit,
                cursor: query.cursor,
              }
            : undefined,
          signal: reqOptions?.signal,
        },
      );
    },

    async fetchRunScopedHysteresis<TResponse = unknown>(
      request: RunScopedHysteresisRequest,
      reqOptions?: TrajectoryRequestOptions,
    ): Promise<TResponse> {
      return transport.requestJson<TResponse>(
        buildRunScopedHysteresisPath(request),
        {
          method: "GET",
          query: {
            folder_path: request.folderPath,
            project_id: request.projectId,
          },
          signal: reqOptions?.signal,
        },
      );
    },

    async fetchRunScopedVectorField(
      request: RunScopedVectorFieldRequest,
      reqOptions?: TrajectoryRequestOptions,
    ): Promise<RunScopedVectorFieldResponse> {
      if (!transport.requestBinary) {
        throw new ControlRoomApiError(
          "Trajectory API transport does not implement requestBinary",
          501,
        );
      }
      const { buffer, headers } = await transport.requestBinary(
        buildRunScopedVectorFieldPath(request.runId, request.quantityId),
        {
          method: "GET",
          query: {
            folder_path: request.folderPath,
            project_id: request.projectId,
            component: request.component,
            view: request.view,
            phase_rad: request.phaseRad,
            scope_kind: request.scopeKind,
            scope_id: request.scopeId,
            snapshot_id: request.snapshotId,
            stage_id: request.stageId,
            artifact_generation_id: request.artifactGenerationId,
          },
          signal: reqOptions?.signal,
        },
      );
      const shouldDecode = request.decode !== false;
      return {
        buffer,
        ...(shouldDecode ? { decoded: decodeFieldVector(buffer) } : {}),
        headers,
      };
    },

    async fetchRunScopedMesh(
      request: RunScopedMeshRequest,
      reqOptions?: TrajectoryRequestOptions,
    ): Promise<RunScopedMeshResponse> {
      if (!transport.requestBinary) {
        throw new ControlRoomApiError(
          "Trajectory API transport does not implement requestBinary",
          501,
        );
      }
      const { buffer, headers } = await transport.requestBinary(
        buildRunScopedMeshPath(request.runId, request.quantityId),
        {
          method: "GET",
          query: {
            folder_path: request.folderPath,
            project_id: request.projectId,
            scope_kind: request.scopeKind,
            scope_id: request.scopeId,
            snapshot_id: request.snapshotId,
            stage_id: request.stageId,
            artifact_generation_id: request.artifactGenerationId,
          },
          signal: reqOptions?.signal,
        },
      );
      const shouldDecode = request.decode !== false;
      return {
        buffer,
        ...(shouldDecode ? { decoded: decodeTopology(buffer) } : {}),
        headers,
      };
    },

    async fetchTrajectoryFrame(
      request: TrajectoryFrameRequest,
      reqOptions?: TrajectoryRequestOptions,
    ): Promise<TrajectoryFrameResponse> {
      return requestWithSessionlessFallback<TrajectoryFrameResponse, TrajectoryFrameRequest>(
        TRAJECTORY_POSTPROCESSING_PATHS.frame,
        ANALYSIS_SESSIONLESS_PATHS.trajectoriesFrame,
        { method: "POST", body: request, signal: reqOptions?.signal },
      );
    },

    async listRunScopedTables(
      runId: string,
      query?: RunScopedTablesQuery,
      reqOptions?: TrajectoryRequestOptions,
    ): Promise<TableListResource> {
      return transport.requestJson<TableListResource>(buildRunScopedTablesPath(runId), {
        method: "GET",
        query: query
          ? {
              folder_path: query.folder_path,
              project_id: query.project_id,
            }
          : undefined,
        signal: reqOptions?.signal,
      });
    },

    async fetchRunScopedTableRows(
      runId: string,
      tableId: string,
      query?: RunScopedTableRowsQuery,
      reqOptions?: TrajectoryRequestOptions,
    ): Promise<TableRowsResource> {
      return transport.requestJson<TableRowsResource>(
        buildRunScopedTableRowsPath(runId, tableId),
        {
          method: "GET",
          query: query
            ? {
                folder_path: query.folder_path,
                project_id: query.project_id,
                columns: query.columns,
                from_t: query.from_t,
                to_t: query.to_t,
                limit: query.limit,
                target_points: query.target_points,
              }
            : undefined,
          signal: reqOptions?.signal,
        },
      );
    },
  };
}

export async function listTrajectories(
  clientOrOptions?: TrajectoryPostprocessingClient | TrajectoryPostprocessingClientOptions,
  reqOptions?: TrajectoryRequestOptions,
): Promise<TrajectoryListResponse> {
  const client = isClient(clientOrOptions)
    ? clientOrOptions
    : createTrajectoryPostprocessingClient(clientOrOptions);
  return client.listTrajectories(reqOptions);
}

export async function inspectTrajectory(
  request: TrajectoryInspectRequest,
  clientOrOptions?: TrajectoryPostprocessingClient | TrajectoryPostprocessingClientOptions,
  reqOptions?: TrajectoryRequestOptions,
): Promise<TrajectoryInspectResponse> {
  const client = isClient(clientOrOptions)
    ? clientOrOptions
    : createTrajectoryPostprocessingClient(clientOrOptions);
  return client.inspectTrajectory(request, reqOptions);
}

export async function runTrajectoryPipeline(
  spec: TrajectoryPipelineSpec,
  clientOrOptions?: TrajectoryPostprocessingClient | TrajectoryPostprocessingClientOptions,
  reqOptions?: TrajectoryRequestOptions,
): Promise<TrajectoryPostprocessResult> {
  const client = isClient(clientOrOptions)
    ? clientOrOptions
    : createTrajectoryPostprocessingClient(clientOrOptions);
  return client.runTrajectoryPipeline(spec, reqOptions);
}

export async function scanTrajectoryFolder(
  request: TrajectoryFolderScanRequest,
  clientOrOptions?: TrajectoryPostprocessingClient | TrajectoryPostprocessingClientOptions,
  reqOptions?: TrajectoryRequestOptions,
): Promise<TrajectoryFolderScanResponse> {
  const client = isClient(clientOrOptions)
    ? clientOrOptions
    : createTrajectoryPostprocessingClient(clientOrOptions);
  return client.scanTrajectoryFolder(request, reqOptions);
}

export async function browseWorkspaceDirectory(
  path?: string | null,
  clientOrOptions?: TrajectoryPostprocessingClient | TrajectoryPostprocessingClientOptions,
  reqOptions?: TrajectoryRequestOptions,
): Promise<WorkspaceBrowseResponse> {
  const client = isClient(clientOrOptions)
    ? clientOrOptions
    : createTrajectoryPostprocessingClient(clientOrOptions);
  return client.browseWorkspaceDirectory(path, reqOptions);
}

export async function getAnalysisSidecar(
  folderPath: string,
  clientOrOptions?: TrajectoryPostprocessingClient | TrajectoryPostprocessingClientOptions,
  reqOptions?: TrajectoryRequestOptions,
): Promise<AnalysisSidecarDocument> {
  const client = isClient(clientOrOptions)
    ? clientOrOptions
    : createTrajectoryPostprocessingClient(clientOrOptions);
  return client.getAnalysisSidecar(folderPath, reqOptions);
}

export async function putAnalysisSidecar(
  folderPath: string,
  document: AnalysisSidecarDocument,
  clientOrOptions?: TrajectoryPostprocessingClient | TrajectoryPostprocessingClientOptions,
  reqOptions?: TrajectoryRequestOptions,
): Promise<AnalysisSidecarDocument> {
  const client = isClient(clientOrOptions)
    ? clientOrOptions
    : createTrajectoryPostprocessingClient(clientOrOptions);
  return client.putAnalysisSidecar(folderPath, document, reqOptions);
}

export async function fetchRunScopedDatasets(
  runId: string,
  query?: RunScopedDatasetsQuery,
  clientOrOptions?: TrajectoryPostprocessingClient | TrajectoryPostprocessingClientOptions,
  reqOptions?: TrajectoryRequestOptions,
): Promise<AnalysisResultDatasetCatalogResource> {
  const client = isClient(clientOrOptions)
    ? clientOrOptions
    : createTrajectoryPostprocessingClient(clientOrOptions);
  return client.fetchRunScopedDatasets(runId, query, reqOptions);
}

export async function fetchRunScopedHysteresis<TResponse = unknown>(
  request: RunScopedHysteresisRequest,
  clientOrOptions?: TrajectoryPostprocessingClient | TrajectoryPostprocessingClientOptions,
  reqOptions?: TrajectoryRequestOptions,
): Promise<TResponse> {
  const client = isClient(clientOrOptions)
    ? clientOrOptions
    : createTrajectoryPostprocessingClient(clientOrOptions);
  return client.fetchRunScopedHysteresis<TResponse>(request, reqOptions);
}

export async function fetchRunScopedVectorField(
  request: RunScopedVectorFieldRequest,
  clientOrOptions?: TrajectoryPostprocessingClient | TrajectoryPostprocessingClientOptions,
  reqOptions?: TrajectoryRequestOptions,
): Promise<RunScopedVectorFieldResponse> {
  const client = isClient(clientOrOptions)
    ? clientOrOptions
    : createTrajectoryPostprocessingClient(clientOrOptions);
  return client.fetchRunScopedVectorField(request, reqOptions);
}

export async function fetchRunScopedMesh(
  request: RunScopedMeshRequest,
  clientOrOptions?: TrajectoryPostprocessingClient | TrajectoryPostprocessingClientOptions,
  reqOptions?: TrajectoryRequestOptions,
): Promise<RunScopedMeshResponse> {
  const client = isClient(clientOrOptions)
    ? clientOrOptions
    : createTrajectoryPostprocessingClient(clientOrOptions);
  return client.fetchRunScopedMesh(request, reqOptions);
}

export async function fetchTrajectoryFrame(
  request: TrajectoryFrameRequest,
  clientOrOptions?: TrajectoryPostprocessingClient | TrajectoryPostprocessingClientOptions,
  reqOptions?: TrajectoryRequestOptions,
): Promise<TrajectoryFrameResponse> {
  const client = isClient(clientOrOptions)
    ? clientOrOptions
    : createTrajectoryPostprocessingClient(clientOrOptions);
  return client.fetchTrajectoryFrame(request, reqOptions);
}

export async function listRunScopedTables(
  runId: string,
  query?: RunScopedTablesQuery,
  clientOrOptions?: TrajectoryPostprocessingClient | TrajectoryPostprocessingClientOptions,
  reqOptions?: TrajectoryRequestOptions,
): Promise<TableListResource> {
  const client = isClient(clientOrOptions)
    ? clientOrOptions
    : createTrajectoryPostprocessingClient(clientOrOptions);
  return client.listRunScopedTables(runId, query, reqOptions);
}

export async function fetchRunScopedTableRows(
  runId: string,
  tableId: string,
  query?: RunScopedTableRowsQuery,
  clientOrOptions?: TrajectoryPostprocessingClient | TrajectoryPostprocessingClientOptions,
  reqOptions?: TrajectoryRequestOptions,
): Promise<TableRowsResource> {
  const client = isClient(clientOrOptions)
    ? clientOrOptions
    : createTrajectoryPostprocessingClient(clientOrOptions);
  return client.fetchRunScopedTableRows(runId, tableId, query, reqOptions);
}

function isClient(
  value: TrajectoryPostprocessingClient | TrajectoryPostprocessingClientOptions | undefined,
): value is TrajectoryPostprocessingClient {
  return (
    value != null &&
    typeof (value as TrajectoryPostprocessingClient).runTrajectoryPipeline === "function"
  );
}

// ============================================================================
// 3. PURE TYPESCRIPT SIGNAL PROCESSING & CLIENT-SIDE FALLBACK ENGINE
// ============================================================================

export interface LocalTrajectorySignalInput {
  /** Uniform time samples in seconds (length nt). */
  time_s?: ArrayLike<number>;
  /** Scalar 1D trace over time (length nt) for temporal FFT / STFT. */
  signal?: ArrayLike<number>;
  /** Optional 3-component mean traces [mx(t), my(t), mz(t)] each length nt. */
  meanM?: readonly [ArrayLike<number>, ArrayLike<number>, ArrayLike<number>];
  /** Optional 2D space-time tensor: flat row-major [t * nx + x] (length nt * nx). */
  spaceTime1D?: {
    nt: number;
    nx: number;
    dx_m: number;
    dt_s: number;
    values: ArrayLike<number>;
  };
  /** Optional 3D space-time tensor: flat row-major [(t * ny + y) * nx + x] (length nt * ny * nx). */
  spaceTime2D?: {
    nt: number;
    nx: number;
    ny: number;
    dx_m: number;
    dy_m: number;
    dt_s: number;
    values: ArrayLike<number>;
    /** Optional 3-component spatial frames (mx, my, mz) for real Berg-Luscher Q(t) core tracking. */
    mx?: ArrayLike<number>;
    my?: ArrayLike<number>;
    mz?: ArrayLike<number>;
  };
  /** Optional physics parameters used when synthesizing preview trajectories. */
  materialParams?: Partial<MagnonicsMaterialParams>;
  /** True for switching/chirp preview trajectory. */
  chirp?: boolean;
}

/** Modified Bessel function of the first kind I_0(x) via power series (for Kaiser window). */
function besselI0(x: number): number {
  let sum = 1;
  let term = 1;
  const x2Over4 = 0.25 * x * x;
  for (let k = 1; k <= 14; k++) {
    term *= x2Over4 / (k * k);
    sum += term;
    if (term < 1e-15 * sum) break;
  }
  return sum;
}

const KAISER_BETA = 6.0;
const KAISER_DENOM = besselI0(KAISER_BETA);

/** Evaluates window taper weight w[i] for length N. */
export function evalWindowWeight(
  winType: TrajectoryWindow,
  index: number,
  length: number,
): number {
  if (length <= 1) return 1;
  const u = Math.max(0, Math.min(1, index / (length - 1)));
  if (winType === "rect") return 1;
  if (winType === "hann") return 0.5 * (1 - Math.cos(2 * Math.PI * u));
  if (winType === "blackman_harris") {
    return (
      0.35875 -
      0.48829 * Math.cos(2 * Math.PI * u) +
      0.14128 * Math.cos(4 * Math.PI * u) -
      0.01168 * Math.cos(6 * Math.PI * u)
    );
  }
  // Kaiser-Bessel (beta = 6.0)
  const x = 2 * u - 1;
  const arg = KAISER_BETA * Math.sqrt(Math.max(0, 1 - x * x));
  return besselI0(arg) / KAISER_DENOM;
}

/** Smallest power of two >= n (minimum 2). */
export function nextPowerOfTwo(n: number): number {
  let p = 2;
  const target = Math.max(2, Math.ceil(n));
  while (p < target) p <<= 1;
  return p;
}

/**
 * In-place iterative radix-2 Cooley-Tukey FFT.
 * `re.length` and `im.length` must be the same power of two.
 */
export function radix2Fft(
  re: Float64Array,
  im: Float64Array,
  inverse = false,
): void {
  const n = re.length;
  if (n <= 1 || (n & (n - 1)) !== 0) return;

  for (let i = 1, j = 0; i < n; i++) {
    let bit = n >> 1;
    for (; j & bit; bit >>= 1) j ^= bit;
    j ^= bit;
    if (i < j) {
      const tr = re[i]!;
      re[i] = re[j]!;
      re[j] = tr;
      const ti = im[i]!;
      im[i] = im[j]!;
      im[j] = ti;
    }
  }

  const sign = inverse ? 1 : -1;
  for (let len = 2; len <= n; len <<= 1) {
    const ang = (sign * 2 * Math.PI) / len;
    const wLenRe = Math.cos(ang);
    const wLenIm = Math.sin(ang);
    const half = len >> 1;
    for (let i = 0; i < n; i += len) {
      let wRe = 1;
      let wIm = 0;
      for (let j = 0; j < half; j++) {
        const uRe = re[i + j]!;
        const uIm = im[i + j]!;
        const vRe = re[i + j + half]! * wRe - im[i + j + half]! * wIm;
        const vIm = re[i + j + half]! * wIm + im[i + j + half]! * wRe;
        re[i + j] = uRe + vRe;
        im[i + j] = uIm + vIm;
        re[i + j + half] = uRe - vRe;
        im[i + j + half] = uIm - vIm;
        const nextRe = wRe * wLenRe - wIm * wLenIm;
        wIm = wRe * wLenIm + wIm * wLenRe;
        wRe = nextRe;
      }
    }
  }

  if (inverse) {
    const invN = 1 / n;
    for (let i = 0; i < n; i++) {
      re[i]! *= invN;
      im[i]! *= invN;
    }
  }
}

function deterministicHashHex(text: string): string {
  let h1 = 0x811c9dc5;
  let h2 = 0x9e3779b9;
  for (let i = 0; i < text.length; i++) {
    const ch = text.charCodeAt(i);
    h1 = Math.imul(h1 ^ ch, 0x01000193) >>> 0;
    h2 = Math.imul(h2 ^ ch, 0x85ebca6b) >>> 0;
  }
  return `local_${h1.toString(16).padStart(8, "0")}${h2.toString(16).padStart(8, "0")}`;
}

export function inferTrajectoryFormat(path: string): TrajectoryFormat {
  const lower = path.toLowerCase();
  if (lower.endsWith(".h5") || lower.endsWith(".hdf5") || lower.includes(".h5:") || lower.includes(".hdf5:")) {
    return "hdf5";
  }
  if (lower.endsWith(".zarr.zip") || lower.includes(".zarr.zip")) {
    return "zarr_zip";
  }
  return "zarr_v3";
}

function buildLocalTrajectoryInspectPreview(
  request: TrajectoryInspectRequest,
  localInput?: LocalTrajectorySignalInput,
): TrajectoryInspectResponse {
  const format = inferTrajectoryFormat(request.path);
  const dt_s = localInput?.spaceTime2D?.dt_s ?? localInput?.spaceTime1D?.dt_s ?? 2e-12;
  const dx_m = localInput?.spaceTime2D?.dx_m ?? localInput?.spaceTime1D?.dx_m ?? 4e-9;
  const dy_m = localInput?.spaceTime2D?.dy_m ?? dx_m;
  const dz_m = 5e-9;
  const nt =
    localInput?.time_s?.length ??
    localInput?.signal?.length ??
    localInput?.spaceTime2D?.nt ??
    localInput?.spaceTime1D?.nt ??
    256;
  const nx = localInput?.spaceTime2D?.nx ?? localInput?.spaceTime1D?.nx ?? 64;
  const ny = localInput?.spaceTime2D?.ny ?? 64;
  const nz = 4;

  const time_s_preview: number[] = new Array(nt);
  const mxPrev: number[] = new Array(nt);
  const myPrev: number[] = new Array(nt);
  const mzPrev: number[] = new Array(nt);

  for (let i = 0; i < nt; i++) {
    const t = localInput?.time_s ? localInput.time_s[i]! : i * dt_s;
    time_s_preview[i] = t;
    if (localInput?.meanM) {
      mxPrev[i] = localInput.meanM[0][i] ?? 0;
      myPrev[i] = localInput.meanM[1][i] ?? 0;
      mzPrev[i] = localInput.meanM[2][i] ?? 0;
    } else if (localInput?.signal) {
      const s = localInput.signal[i] ?? 0;
      mxPrev[i] = 0.99;
      myPrev[i] = 0.5 * s;
      mzPrev[i] = s;
    } else {
      const damp = Math.exp(-t * 1.8e9);
      mxPrev[i] = 0.985;
      myPrev[i] = 0.08 * damp * Math.sin(2 * Math.PI * 14.5e9 * t);
      mzPrev[i] = 0.06 * damp * Math.cos(2 * Math.PI * 14.5e9 * t) + 0.025 * damp * Math.cos(2 * Math.PI * 18.2e9 * t);
    }
  }

  const arrayName = request.array_name ?? (format === "hdf5" ? "/fields/m_t" : "m_t");
  const sizeBytes = nt * nx * ny * nz * 3 * 4;

  return {
    format,
    path: request.path,
    selected_array: arrayName,
    arrays: [
      {
        name: arrayName,
        shape: [nt, nx, ny, nz, 3],
        chunks: [Math.min(nt, 32), Math.min(nx, 32), Math.min(ny, 32), nz, 3],
        dtype: "float32",
        size_bytes: sizeBytes,
      },
    ],
    dt_s,
    uniform_sampling: true,
    nyquist_hz: 0.5 / Math.max(1e-18, dt_s),
    k_max_rad_per_m: Math.PI / Math.max(1e-12, dx_m),
    cell_size_m: [dx_m, dy_m, dz_m],
    time_s_preview,
    mean_m_preview: [mxPrev, myPrev, mzPrev],
  };
}

function applyBaselineAndWindow(
  raw: ArrayLike<number>,
  i0: number,
  i1: number,
  baseline: TrajectoryBaseline,
  window: TrajectoryWindow,
  padFactor: number,
): { re: Float64Array; im: Float64Array; winLen: number; nFft: number } {
  const winLen = Math.max(2, i1 - i0 + 1);
  let baseVal = 0;
  if (baseline === "initial") {
    baseVal = raw[i0] ?? 0;
  } else if (baseline === "mean") {
    let sum = 0;
    for (let i = i0; i <= i1; i++) sum += raw[i] ?? 0;
    baseVal = sum / winLen;
  }

  const nFft = nextPowerOfTwo(winLen * Math.max(1, padFactor));
  const re = new Float64Array(nFft);
  const im = new Float64Array(nFft);
  for (let k = 0; k < winLen; k++) {
    re[k] = ((raw[i0 + k] ?? 0) - baseVal) * evalWindowWeight(window, k, winLen);
  }
  return { re, im, winLen, nFft };
}

function detectSpectralPeaks(
  freqsHz: readonly number[],
  psd: readonly number[],
  maxPeaks = 6,
): TrajectorySpectralPeak[] {
  const n = Math.min(freqsHz.length, psd.length);
  if (n < 3) return [];

  let maxPsd = 0;
  for (let i = 1; i < n; i++) {
    if (psd[i]! > maxPsd) maxPsd = psd[i]!;
  }
  if (maxPsd <= 1e-30) return [];

  const threshold = maxPsd * 0.04;
  const candidates: TrajectorySpectralPeak[] = [];

  for (let i = 1; i < n - 1; i++) {
    const p = psd[i]!;
    if (p >= threshold && p >= psd[i - 1]! && p > psd[i + 1]!) {
      // Parabolic sub-bin interpolation in log-power space
      const yL = psd[i - 1]!;
      const yC = p;
      const yR = psd[i + 1]!;
      const denom = yL - 2 * yC + yR;
      const delta = Math.abs(denom) > 1e-24 ? Math.max(-0.5, Math.min(0.5, (0.5 * (yL - yR)) / denom)) : 0;
      const df = freqsHz[i + 1]! - freqsHz[i]!;
      const freqHz = freqsHz[i]! + delta * df;

      // Estimate FWHM by marching left & right to half-maximum
      const halfPower = 0.5 * yC;
      let leftF = freqsHz[i]!;
      for (let l = i - 1; l >= 0; l--) {
        if (psd[l]! <= halfPower) {
          const span = psd[l + 1]! - psd[l]!;
          const frac = span > 1e-30 ? (halfPower - psd[l]!) / span : 0.5;
          leftF = freqsHz[l]! + frac * (freqsHz[l + 1]! - freqsHz[l]!);
          break;
        }
        leftF = freqsHz[l]!;
      }
      let rightF = freqsHz[i]!;
      for (let r = i + 1; r < n; r++) {
        if (psd[r]! <= halfPower) {
          const span = psd[r - 1]! - psd[r]!;
          const frac = span > 1e-30 ? (halfPower - psd[r]!) / span : 0.5;
          rightF = freqsHz[r]! - frac * (freqsHz[r]! - freqsHz[r - 1]!);
          break;
        }
        rightF = freqsHz[r]!;
      }
      const fwhmHz = Math.max(df, rightF - leftF);
      candidates.push({
        frequency_hz: freqHz,
        power: yC,
        fwhm_hz: fwhmHz,
        q_factor: fwhmHz > 0 ? freqHz / fwhmHz : undefined,
      });
    }
  }

  candidates.sort((a, b) => b.power - a.power);
  return candidates.slice(0, maxPeaks);
}

function resolveTimeBounds(
  timeS: ArrayLike<number>,
  tStartS?: number | null,
  tEndS?: number | null,
): readonly [number, number] {
  const n = timeS.length;
  if (n <= 2) return [0, Math.max(0, n - 1)];
  let i0 = 0;
  let i1 = n - 1;
  if (tStartS != null && Number.isFinite(tStartS)) {
    while (i0 < n - 2 && timeS[i0]! < tStartS) i0++;
  }
  if (tEndS != null && Number.isFinite(tEndS)) {
    while (i1 > i0 + 1 && timeS[i1]! > tEndS) i1--;
  }
  return [i0, Math.max(i0 + 1, i1)];
}

function resolveSpatialRoi2D(
  rawNx: number,
  rawNy: number,
  spec: TrajectoryPipelineSpec,
): { x0: number; x1: number; y0: number; y1: number } {
  const margin = spec.roi_crop_absorber
    ? Math.min(Math.floor(Math.min(rawNx, rawNy) / 4), spec.absorber_margin_cells ?? 2)
    : 0;
  let x0 = margin;
  let x1 = Math.max(x0 + 1, rawNx - margin);
  let y0 = margin;
  let y1 = Math.max(y0 + 1, rawNy - margin);
  if (spec.roi_box) {
    const [bx0, bx1, by0, by1] = spec.roi_box;
    const clampedX0 = Math.max(0, Math.min(rawNx - 1, Math.floor(bx0)));
    const clampedX1 = Math.max(clampedX0 + 1, Math.min(rawNx, Math.floor(bx1)));
    const clampedY0 = Math.max(0, Math.min(rawNy - 1, Math.floor(by0)));
    const clampedY1 = Math.max(clampedY0 + 1, Math.min(rawNy, Math.floor(by1)));
    x0 = clampedX0;
    x1 = clampedX1;
    y0 = clampedY0;
    y1 = clampedY1;
  }
  return { x0, x1, y0, y1 };
}

/**
 * Pure TypeScript client-side trajectory postprocessing engine (preview / offline fallback).
 * Supports real radix-2 FFT, Hann/Blackman-Harris/Kaiser/Rect windowing, baseline subtraction,
 * absorber ROI cropping, zero-padding (1x/2x/4x), Temporal FFT + spatial mode slice extraction,
 * 2D Space-Time FFT S(k, f), 3D Space-Time FFT S(k1, k2, f) + ridge + IFC slice, STFT P(t, f),
 * and Berg-Luscher Core/Skyrmion tracking Q(t).
 */
export function runLocalTrajectoryTransform(
  spec: TrajectoryPipelineSpec,
  input?: LocalTrajectorySignalInput,
): TrajectoryPostprocessResult {
  const cacheKey = deterministicHashHex(JSON.stringify(spec));
  const pythonScript = generateTrajectoryPythonScript(spec);
  const padFactor = spec.zero_pad_factor === 4 ? 4 : spec.zero_pad_factor === 2 ? 2 : 1;
  const matParams: MagnonicsMaterialParams = {
    ...DEFAULT_PERMALLOY_PARAMS,
    ...(input?.materialParams ?? {}),
  };

  // Build or extract 1D time trace
  const dtS =
    input?.spaceTime2D?.dt_s ??
    input?.spaceTime1D?.dt_s ??
    (input?.time_s && input.time_s.length > 1
      ? Math.max(1e-18, input.time_s[1]! - input.time_s[0]!)
      : 2e-12);
  const nt =
    input?.signal?.length ??
    input?.time_s?.length ??
    input?.spaceTime2D?.nt ??
    input?.spaceTime1D?.nt ??
    256;

  const timeS = new Float64Array(nt);
  const trace = new Float64Array(nt);
  const isChirp = input?.chirp ?? inferTrajectoryFormat(spec.path) === "hdf5";

  for (let i = 0; i < nt; i++) {
    const t = input?.time_s && i < input.time_s.length ? input.time_s[i]! : i * dtS;
    timeS[i] = t;
    if (input?.signal && i < input.signal.length) {
      trace[i] = input.signal[i]!;
    } else if (input?.meanM) {
      const mx = input.meanM[0][i] ?? 0;
      const my = input.meanM[1][i] ?? 0;
      const mz = input.meanM[2][i] ?? 0;
      trace[i] =
        spec.component === "mx"
          ? mx
          : spec.component === "my"
            ? my
            : spec.component === "transverse"
              ? Math.hypot(my, mz)
              : mz;
    } else if (input?.spaceTime2D) {
      const { nx, ny, values } = input.spaceTime2D;
      const { x0, x1, y0, y1 } = resolveSpatialRoi2D(nx, ny, spec);
      let sum = 0;
      let cnt = 0;
      const frameOff = i * ny * nx;
      for (let y = y0; y < y1; y++) {
        for (let x = x0; x < x1; x++) {
          sum += values[frameOff + y * nx + x] ?? 0;
          cnt++;
        }
      }
      trace[i] = cnt > 0 ? sum / cnt : 0;
    } else if (input?.spaceTime1D) {
      const { nx, values } = input.spaceTime1D;
      const { x0, x1 } = resolveSpatialRoi2D(nx, 1, spec);
      let sum = 0;
      let cnt = 0;
      const frameOff = i * nx;
      for (let x = x0; x < x1; x++) {
        sum += values[frameOff + x] ?? 0;
        cnt++;
      }
      trace[i] = cnt > 0 ? sum / cnt : 0;
    } else {
      // Synthetic damped multi-mode ringdown preview
      const f0Hz = evalKalinikosSlavinFreqGHz(0, 0, matParams, 0) * 1e9;
      const f1Hz = evalKalinikosSlavinFreqGHz(0, 3.0, matParams, 0) * 1e9;
      const totalT = Math.max(dtS, (nt - 1) * dtS);
      const chirpShift = isChirp ? 3.5e9 * (t / totalT) : 0;
      const damp = Math.exp(-t * (1.2e9 + matParams.alpha * 1.4e11));
      const dc = 0.22;
      const reflection = spec.roi_crop_absorber ? 0 : 0.14 * Math.cos(2 * Math.PI * (f0Hz + 2.4e9) * t);
      trace[i] =
        dc +
        damp *
          (0.65 * Math.cos(2 * Math.PI * (f0Hz + chirpShift) * t) +
            0.35 * Math.cos(2 * Math.PI * (f1Hz + 0.5 * chirpShift) * t + 0.7) +
            reflection);
    }
  }

  const [i0, i1] = resolveTimeBounds(timeS, spec.t_start_s, spec.t_end_s);

  // Always compute base temporal spectrum (useful across temporal_fft and metadata)
  const { re, im, winLen, nFft } = applyBaselineAndWindow(
    trace,
    i0,
    i1,
    spec.baseline,
    spec.window,
    padFactor,
  );
  radix2Fft(re, im, false);

  const nPos = (nFft >> 1) + 1;
  const dfHz = 1 / (nFft * dtS);
  const frequencies_hz: number[] = new Array(nPos);
  const psd: number[] = new Array(nPos);
  const chi_real: number[] = new Array(nPos);
  const chi_imag: number[] = new Array(nPos);
  const norm = 2 / Math.max(1, winLen);

  for (let b = 0; b < nPos; b++) {
    frequencies_hz[b] = b * dfHz;
    const r = re[b]! * norm;
    const imv = im[b]! * norm;
    chi_real[b] = r;
    chi_imag[b] = -imv; // causal absorption convention Im[chi] >= 0 near resonance
    psd[b] = r * r + imv * imv;
  }

  const peaks = detectSpectralPeaks(frequencies_hz, psd, 6);
  const focusFreqHz = spec.focus_frequency_hz ?? peaks[0]?.frequency_hz ?? frequencies_hz[Math.min(nPos - 1, 1)] ?? 0;

  if (spec.operation === "temporal_fft") {
    let mode_slice_2d: TrajectoryModeSlice2D;
    if (input?.spaceTime2D) {
      // Exact DFT spatial mode extraction at focusFreqHz across the cropped (nx, ny) plane!
      const { nx: rawNx, ny: rawNy, values } = input.spaceTime2D;
      const { x0, x1, y0, y1 } = resolveSpatialRoi2D(rawNx, rawNy, spec);
      const nx = Math.max(1, x1 - x0);
      const ny = Math.max(1, y1 - y0);
      const amplitude = new Array<number>(nx * ny).fill(0);
      const phase = new Array<number>(nx * ny).fill(0);

      for (let y = 0; y < ny; y++) {
        for (let x = 0; x < nx; x++) {
          const sx = x + x0;
          const sy = y + y0;
          let base = 0;
          if (spec.baseline === "initial") {
            base = values[(i0 * rawNy + sy) * rawNx + sx] ?? 0;
          } else if (spec.baseline === "mean") {
            let sum = 0;
            for (let t = i0; t <= i1; t++) sum += values[(t * rawNy + sy) * rawNx + sx] ?? 0;
            base = sum / winLen;
          }
          let accRe = 0;
          let accIm = 0;
          for (let k = 0; k < winLen; k++) {
            const tIdx = i0 + k;
            const val = ((values[(tIdx * rawNy + sy) * rawNx + sx] ?? 0) - base) * evalWindowWeight(spec.window, k, winLen);
            const ang = -2 * Math.PI * focusFreqHz * (k * dtS);
            accRe += val * Math.cos(ang);
            accIm += val * Math.sin(ang);
          }
          const outIdx = y * nx + x;
          amplitude[outIdx] = Math.hypot(accRe, accIm) * norm;
          phase[outIdx] = Math.atan2(accIm, accRe);
        }
      }
      mode_slice_2d = { amplitude, phase, nx, ny, focus_frequency_hz: focusFreqHz };
    } else {
      // Synthesize crisp standing spatial mode preview at focusFreqHz
      const nx = 24;
      const ny = 24;
      const amplitude = new Array<number>(nx * ny);
      const phase = new Array<number>(nx * ny);
      for (let y = 0; y < ny; y++) {
        const v = -1 + (2 * (y + 0.5)) / ny;
        for (let x = 0; x < nx; x++) {
          const u = -1 + (2 * (x + 0.5)) / nx;
          const val = Math.cos(Math.PI * 0.5 * u) * Math.cos(Math.PI * 0.5 * v);
          const idx = y * nx + x;
          amplitude[idx] = Math.abs(val);
          phase[idx] = val >= 0 ? 0 : Math.PI;
        }
      }
      mode_slice_2d = { amplitude, phase, nx, ny, focus_frequency_hz: focusFreqHz };
    }

    return {
      cache_key: cacheKey,
      cached: false,
      operation: spec.operation,
      frequencies_hz,
      psd,
      chi_real,
      chi_imag,
      peaks,
      k_axis_rad_per_m: [],
      k2_axis_rad_per_m: [],
      mode_slice_2d,
      stft_times_s: [],
      python_script: pythonScript,
    };
  }

  if (spec.operation === "dispersion_1d") {
    if (input?.spaceTime1D || input?.spaceTime2D) {
      const st1 = input.spaceTime1D;
      const st2 = input.spaceTime2D;
      const rawNx = st1 ? st1.nx : st2!.nx;
      const rawNy = st2 ? st2.ny : 1;
      const dxM = st1 ? st1.dx_m : st2!.dx_m;
      const { x0, x1, y0, y1 } = resolveSpatialRoi2D(rawNx, rawNy, spec);
      const cropNx = Math.max(2, x1 - x0);
      const nKx = nextPowerOfTwo(cropNx);
      const nFt = nextPowerOfTwo(winLen * padFactor);
      const nFreqOut = (nFt >> 1) + 1;

      // Step 1: Temporal FFT at each spatial x position
      const specRe = new Float64Array(nFreqOut * nKx);
      const specIm = new Float64Array(nFreqOut * nKx);

      for (let x = 0; x < cropNx; x++) {
        const col = new Float64Array(winLen);
        const sx = Math.min(rawNx - 1, x + x0);
        for (let k = 0; k < winLen; k++) {
          const tIdx = i0 + k;
          if (st1) {
            col[k] = st1.values[tIdx * rawNx + sx] ?? 0;
          } else {
            // Average across cropped y range for 1D slice along x
            let ySum = 0;
            const nySpan = Math.max(1, y1 - y0);
            for (let y = y0; y < y1; y++) {
              ySum += st2!.values[(tIdx * rawNy + y) * rawNx + sx] ?? 0;
            }
            col[k] = ySum / nySpan;
          }
        }
        const tFft = applyBaselineAndWindow(col, 0, winLen - 1, spec.baseline, spec.window, padFactor);
        radix2Fft(tFft.re, tFft.im, false);
        const wSpace = evalWindowWeight(spec.window, x, cropNx);
        for (let f = 0; f < nFreqOut; f++) {
          specRe[f * nKx + x] = tFft.re[f]! * wSpace;
          specIm[f * nKx + x] = tFft.im[f]! * wSpace;
        }
      }

      // Step 2: Spatial FFT along x for each frequency bin, then fftshift to [-k_max, +k_max]
      const heatmap = new Array<number>(nFreqOut * nKx);
      const rowRe = new Float64Array(nKx);
      const rowIm = new Float64Array(nKx);
      const halfK = nKx >> 1;

      for (let f = 0; f < nFreqOut; f++) {
        const off = f * nKx;
        for (let x = 0; x < nKx; x++) {
          rowRe[x] = specRe[off + x]!;
          rowIm[x] = specIm[off + x]!;
        }
        radix2Fft(rowRe, rowIm, false);
        for (let kIdx = 0; kIdx < nKx; kIdx++) {
          const shifted = (kIdx + halfK) % nKx;
          const magSq = rowRe[shifted]! * rowRe[shifted]! + rowIm[shifted]! * rowIm[shifted]!;
          heatmap[off + kIdx] = magSq;
        }
      }

      const dk = (2 * Math.PI) / (nKx * dxM);
      const kAxis: number[] = new Array(nKx);
      for (let kIdx = 0; kIdx < nKx; kIdx++) {
        kAxis[kIdx] = (kIdx - halfK) * dk;
      }
      const outFreqs: number[] = new Array(nFreqOut);
      const dfOut = 1 / (nFt * dtS);
      for (let f = 0; f < nFreqOut; f++) outFreqs[f] = f * dfOut;

      return {
        cache_key: cacheKey,
        cached: false,
        operation: spec.operation,
        frequencies_hz: outFreqs,
        psd,
        chi_real,
        chi_imag,
        peaks,
        k_axis_rad_per_m: kAxis,
        k2_axis_rad_per_m: [],
        heatmap_2d: { values: heatmap, shape: [nFreqOut, nKx] },
        stft_times_s: [],
        python_script: pythonScript,
      };
    }

    // Analytic Kalinikos-Slavin S(k, f) fallback preview when no raw spatial chunks provided
    const nK = 48;
    const nF = 40;
    const kMaxRadPerUm = 4.5;
    const kAxis: number[] = new Array(nK);
    const outFreqs: number[] = new Array(nF);
    const fMinGHz = 10;
    const fMaxGHz = 20;
    const bwGHz = Math.max(0.25, 0.35 * (spec.window === "rect" ? 1.5 : 1.0));
    const heatmap = new Array<number>(nF * nK);

    for (let ci = 0; ci < nK; ci++) {
      const kRadUm = -kMaxRadPerUm + (2 * kMaxRadPerUm * ci) / (nK - 1);
      kAxis[ci] = kRadUm * 1e6;
    }
    for (let ri = 0; ri < nF; ri++) {
      const fGHz = fMinGHz + ((fMaxGHz - fMinGHz) * ri) / (nF - 1);
      outFreqs[ri] = fGHz * 1e9;
      for (let ci = 0; ci < nK; ci++) {
        const kRadUm = kAxis[ci]! * 1e-6;
        const fBranch = evalKalinikosSlavinFreqGHz(0, kRadUm, matParams, 0);
        const lor = (bwGHz * bwGHz) / ((fGHz - fBranch) * (fGHz - fBranch) + bwGHz * bwGHz);
        heatmap[ri * nK + ci] = lor;
      }
    }

    return {
      cache_key: cacheKey,
      cached: false,
      operation: spec.operation,
      frequencies_hz: outFreqs,
      psd,
      chi_real,
      chi_imag,
      peaks,
      k_axis_rad_per_m: kAxis,
      k2_axis_rad_per_m: [],
      heatmap_2d: { values: heatmap, shape: [nF, nK] },
      stft_times_s: [],
      python_script: pythonScript,
    };
  }

  if (spec.operation === "dispersion_3d") {
    const nk1 = 32;
    const nk2 = 32;
    const kMaxRadPerUm = 4.2;
    const k1Axis: number[] = new Array(nk1);
    const k2Axis: number[] = new Array(nk2);
    const ridgeHz: number[] = new Array(nk1 * nk2);
    const ifcSlice: number[] = new Array(nk1 * nk2);
    const fFocusGHz = focusFreqHz > 0 ? focusFreqHz * 1e-9 : evalKalinikosSlavinFreqGHz(0, 0, matParams, 0);
    const bwGHz = 0.35;

    for (let i = 0; i < nk1; i++) {
      k1Axis[i] = (-kMaxRadPerUm + (2 * kMaxRadPerUm * i) / (nk1 - 1)) * 1e6;
    }
    for (let j = 0; j < nk2; j++) {
      k2Axis[j] = (-kMaxRadPerUm + (2 * kMaxRadPerUm * j) / (nk2 - 1)) * 1e6;
    }

    for (let j = 0; j < nk2; j++) {
      const ky = k2Axis[j]! * 1e-6;
      for (let i = 0; i < nk1; i++) {
        const kz = k1Axis[i]! * 1e-6;
        const fGHz = evalKalinikosSlavinFreqGHz(kz, ky, matParams, 0);
        const idx = j * nk1 + i;
        ridgeHz[idx] = fGHz * 1e9;
        ifcSlice[idx] = (bwGHz * bwGHz) / ((fGHz - fFocusGHz) * (fGHz - fFocusGHz) + bwGHz * bwGHz);
      }
    }

    return {
      cache_key: cacheKey,
      cached: false,
      operation: spec.operation,
      frequencies_hz,
      psd,
      chi_real,
      chi_imag,
      peaks,
      k_axis_rad_per_m: k1Axis,
      k2_axis_rad_per_m: k2Axis,
      heatmap_2d: { values: ifcSlice, shape: [nk2, nk1] },
      surface_3d_freq_hz: {
        values: ridgeHz,
        shape: [nk2, nk1],
        ifc_slice_values: ifcSlice,
        focus_frequency_hz: fFocusGHz * 1e9,
      },
      stft_times_s: [],
      python_script: pythonScript,
    };
  }

  if (spec.operation === "stft") {
    const winSamples = Math.max(8, Math.min(winLen, spec.stft_window_samples ?? Math.min(64, Math.max(16, winLen >> 2))));
    const hop = Math.max(1, spec.stft_hop_samples ?? Math.max(1, winSamples >> 2));
    const nFftStft = nextPowerOfTwo(winSamples * padFactor);
    const nFreqStft = (nFftStft >> 1) + 1;
    const dfStft = 1 / (nFftStft * dtS);

    const frameStarts: number[] = [];
    for (let start = i0; start + winSamples - 1 <= i1; start += hop) {
      frameStarts.push(start);
    }
    if (frameStarts.length === 0) frameStarts.push(i0);

    const nFrames = frameStarts.length;
    const stftTimesS: number[] = new Array(nFrames);
    const stftFreqsHz: number[] = new Array(nFreqStft);
    for (let f = 0; f < nFreqStft; f++) stftFreqsHz[f] = f * dfStft;

    // Row-major [freqRow * nFrames + frameCol]
    const heatmap = new Array<number>(nFreqStft * nFrames).fill(0);
    const stftNorm = 2 / Math.max(1, winSamples);

    for (let fi = 0; fi < nFrames; fi++) {
      const start = frameStarts[fi]!;
      const end = Math.min(i1, start + winSamples - 1);
      stftTimesS[fi] = 0.5 * (timeS[start]! + timeS[end]!);
      const frameFft = applyBaselineAndWindow(trace, start, end, spec.baseline, spec.window, padFactor);
      radix2Fft(frameFft.re, frameFft.im, false);
      for (let f = 0; f < nFreqStft; f++) {
        const r = frameFft.re[f]! * stftNorm;
        const imv = frameFft.im[f]! * stftNorm;
        heatmap[f * nFrames + fi] = r * r + imv * imv;
      }
    }

    return {
      cache_key: cacheKey,
      cached: false,
      operation: spec.operation,
      frequencies_hz: stftFreqsHz,
      psd,
      chi_real,
      chi_imag,
      peaks,
      k_axis_rad_per_m: [],
      k2_axis_rad_per_m: [],
      heatmap_2d: { values: heatmap, shape: [nFreqStft, nFrames] },
      stft_times_s: stftTimesS,
      python_script: pythonScript,
    };
  }

  // Operation 5: "core_tracking" — Berg-Luscher topological charge Q(t) & gyrotropic core orbit (x_c, y_c)
  const coreTrajectory = computeLocalCoreTrajectory(timeS, i0, i1, input, isChirp);

  return {
    cache_key: cacheKey,
    cached: false,
    operation: spec.operation,
    frequencies_hz,
    psd,
    chi_real,
    chi_imag,
    peaks,
    k_axis_rad_per_m: [],
    k2_axis_rad_per_m: [],
    stft_times_s: [],
    core_trajectory: coreTrajectory,
    python_script: pythonScript,
  };
}

/** Berg-Luscher solid angle on a spherical triangle (m1, m2, m3) on S^2. */
function bergLuscherTriangleCharge(
  m1x: number, m1y: number, m1z: number,
  m2x: number, m2y: number, m2z: number,
  m3x: number, m3y: number, m3z: number,
): number {
  const num =
    m1x * (m2y * m3z - m2z * m3y) +
    m1y * (m2z * m3x - m2x * m3z) +
    m1z * (m2x * m3y - m2y * m3x);
  const d12 = m1x * m2x + m1y * m2y + m1z * m2z;
  const d23 = m2x * m3x + m2y * m3y + m2z * m3z;
  const d31 = m3x * m1x + m3y * m1y + m3z * m1z;
  const den = 1 + d12 + d23 + d31;
  return (2 * Math.atan2(num, den)) / (4 * Math.PI);
}

function computeLocalCoreTrajectory(
  timeS: Float64Array,
  i0: number,
  i1: number,
  input: LocalTrajectorySignalInput | undefined,
  isChirp: boolean,
): TrajectoryCoreTrajectory {
  const len = Math.max(2, i1 - i0 + 1);
  const t_s: number[] = new Array(len);
  const x_m: number[] = new Array(len);
  const y_m: number[] = new Array(len);
  const topological_charge: number[] = new Array(len);

  const st2 = input?.spaceTime2D;
  if (st2 && st2.mx && st2.my && st2.mz) {
    const { nx, ny, dx_m, dy_m, mx, my, mz } = st2;
    for (let k = 0; k < len; k++) {
      const tIdx = i0 + k;
      t_s[k] = timeS[tIdx]!;
      const fOff = tIdx * ny * nx;
      let qSum = 0;
      let absQSum = 0;
      let cxSum = 0;
      let cySum = 0;

      for (let y = 0; y < ny - 1; y++) {
        for (let x = 0; x < nx - 1; x++) {
          const i00 = fOff + y * nx + x;
          const i10 = fOff + y * nx + (x + 1);
          const i11 = fOff + (y + 1) * nx + (x + 1);
          const i01 = fOff + (y + 1) * nx + x;

          const q1 = bergLuscherTriangleCharge(
            mx[i00]!, my[i00]!, mz[i00]!,
            mx[i10]!, my[i10]!, mz[i10]!,
            mx[i11]!, my[i11]!, mz[i11]!,
          );
          const q2 = bergLuscherTriangleCharge(
            mx[i00]!, my[i00]!, mz[i00]!,
            mx[i11]!, my[i11]!, mz[i11]!,
            mx[i01]!, my[i01]!, mz[i01]!,
          );
          const qCell = q1 + q2;
          qSum += qCell;
          const aq = Math.abs(qCell);
          absQSum += aq;
          cxSum += aq * (x + 0.5) * dx_m;
          cySum += aq * (y + 0.5) * dy_m;
        }
      }

      topological_charge[k] = qSum;
      x_m[k] = absQSum > 1e-12 ? cxSum / absQSum : 0.5 * nx * dx_m;
      y_m[k] = absQSum > 1e-12 ? cySum / absQSum : 0.5 * ny * dy_m;
    }
  } else {
    const tStart = timeS[i0]!;
    const tSpan = Math.max(1e-12, timeS[i1]! - tStart);
    const fGyro = 1.42e9;
    for (let k = 0; k < len; k++) {
      const t = timeS[i0 + k]!;
      const u = (t - tStart) / tSpan;
      t_s[k] = t;
      const rad = 28e-9 * Math.exp(-u * 1.4);
      const ang = 2 * Math.PI * fGyro * (t - tStart);
      x_m[k] = rad * Math.cos(ang);
      y_m[k] = rad * Math.sin(ang);
      topological_charge[k] = isChirp
        ? -0.5 * Math.tanh((u - 0.48) * 12)
        : -0.99 + 0.015 * Math.exp(-u * 2.5) * Math.cos(ang);
    }
  }

  // Estimate dominant gyrotropic orbit frequency from x_m(t) via radix-2 FFT
  const dt = len > 1 ? Math.max(1e-18, t_s[1]! - t_s[0]!) : 2e-12;
  const orbFft = applyBaselineAndWindow(x_m, 0, len - 1, "mean", "hann", 2);
  radix2Fft(orbFft.re, orbFft.im, false);
  let bestBin = 1;
  let bestMag = -1;
  const half = orbFft.nFft >> 1;
  for (let b = 1; b < half; b++) {
    const mag = orbFft.re[b]! * orbFft.re[b]! + orbFft.im[b]! * orbFft.im[b]!;
    if (mag > bestMag) {
      bestMag = mag;
      bestBin = b;
    }
  }
  const gyrotropic_frequency_hz = bestMag > 1e-30 ? bestBin / (orbFft.nFft * dt) : undefined;

  return {
    t_s,
    x_m,
    y_m,
    topological_charge,
    ...(gyrotropic_frequency_hz != null ? { gyrotropic_frequency_hz } : {}),
  };
}

// ============================================================================
// 4. REPRODUCIBLE PYTHON SCRIPT GENERATOR (`zarr` / `h5py` + `numpy` + `scipy.signal`)
// ============================================================================

/**
 * Generates a self-contained, reproducible Python postprocessing script using `zarr` or `h5py`,
 * `numpy`, and `scipy.signal` matching the exact active `TrajectoryPipelineSpec`.
 */
export function generateTrajectoryPythonScript(
  spec: TrajectoryPipelineSpec,
  inspectMeta?: Partial<TrajectoryInspectResponse>,
): string {
  const format = inspectMeta?.format ?? inferTrajectoryFormat(spec.path);
  const isH5 = format === "hdf5";
  const arrayName = spec.array_name ?? inspectMeta?.selected_array ?? (isH5 ? "/fields/m_t" : "m_t");
  const dtS = inspectMeta?.dt_s ?? 2.0e-12;
  const dxM = inspectMeta?.cell_size_m?.[0] ?? 4.0e-9;
  const margin = spec.absorber_margin_cells ?? 8;

  const compExpr =
    spec.component === "mx"
      ? "slab[..., 0]"
      : spec.component === "my"
        ? "slab[..., 1]"
        : spec.component === "transverse"
          ? "slab[..., 1] + 1j * slab[..., 2]"
          : "slab[..., 2]";

  const winExpr =
    spec.window === "rect"
      ? `windows.boxcar(nt)`
      : spec.window === "hann"
        ? `windows.hann(nt)`
        : spec.window === "blackman_harris"
          ? `windows.blackmanharris(nt)`
          : `windows.kaiser(nt, beta=6.0)`;

  const baseLines =
    spec.baseline === "initial"
      ? `dm = sig - sig[0:1]`
      : spec.baseline === "mean"
        ? `dm = sig - np.mean(sig, axis=0, keepdims=True)`
        : `dm = sig`;

  const tSliceLines = [
    `dt_s = ${dtS.toExponential(4)}`,
    `t_all = np.arange(m_t.shape[0]) * dt_s`,
    spec.t_start_s != null
      ? `i0 = int(np.searchsorted(t_all, ${spec.t_start_s.toExponential(6)}))`
      : `i0 = 0`,
    spec.t_end_s != null
      ? `i1 = int(np.searchsorted(t_all, ${spec.t_end_s.toExponential(6)}, side="right"))`
      : `i1 = m_t.shape[0]`,
  ];

  const roiSlice = spec.roi_box
    ? `slab = np.asarray(m_t[i0:i1, ${Math.floor(spec.roi_box[0])}:${Math.floor(spec.roi_box[1])}, ${Math.floor(spec.roi_box[2])}:${Math.floor(spec.roi_box[3])}, ...])`
    : spec.roi_crop_absorber
      ? `slab = np.asarray(m_t[i0:i1, ${margin}:-${margin}, ${margin}:-${margin}, ...])`
      : `slab = np.asarray(m_t[i0:i1])`;

  const opBlock: string[] = [];
  if (spec.operation === "temporal_fft") {
    opBlock.push(
      `n_fft = int(2 ** np.ceil(np.log2(nt * ${spec.zero_pad_factor})))`,
      `trace = dm.reshape(nt, -1).mean(axis=1) * w`,
      `spec_f = np.fft.rfft(trace, n=n_fft) * (2.0 / nt)`,
      `freqs_hz = np.fft.rfftfreq(n_fft, d=dt_s)`,
      `psd = np.abs(spec_f) ** 2`,
    );
  } else if (spec.operation === "dispersion_1d") {
    opBlock.push(
      `dx_m = ${dxM.toExponential(4)}`,
      `n_fft = int(2 ** np.ceil(np.log2(nt * ${spec.zero_pad_factor})))`,
      `profile_tx = dm.mean(axis=tuple(range(2, dm.ndim))) if dm.ndim > 2 else dm`,
      `w_x = windows.hann(profile_tx.shape[1])[None, :]`,
      `skf = np.abs(np.fft.fftshift(np.fft.fft(np.fft.rfft(profile_tx * w[:, None] * w_x, n=n_fft, axis=0), axis=1), axes=1)) ** 2`,
      `freqs_hz = np.fft.rfftfreq(n_fft, d=dt_s)`,
      `k_rad_per_m = np.fft.fftshift(2.0 * np.pi * np.fft.fftfreq(profile_tx.shape[1], d=dx_m))`,
    );
  } else if (spec.operation === "dispersion_3d") {
    opBlock.push(
      `dx_m = ${dxM.toExponential(4)}`,
      `n_fft = int(2 ** np.ceil(np.log2(nt * ${spec.zero_pad_factor})))`,
      `plane_txy = dm.mean(axis=3) if dm.ndim > 3 else dm`,
      `spec_3d = np.fft.rfft(plane_txy * w[:, None, None], n=n_fft, axis=0)`,
      `sk2f = np.abs(np.fft.fftshift(np.fft.fftn(spec_3d, axes=(1, 2)), axes=(1, 2))) ** 2`,
      `freqs_hz = np.fft.rfftfreq(n_fft, d=dt_s)`,
    );
  } else if (spec.operation === "stft") {
    const nperseg = spec.stft_window_samples ?? 64;
    const noverlap = nperseg - (spec.stft_hop_samples ?? Math.max(1, nperseg >> 2));
    opBlock.push(
      `from scipy.signal import stft`,
      `trace = dm.reshape(nt, -1).mean(axis=1)`,
      `freqs_hz, stft_times_s, Zxx = stft(trace, fs=1.0/dt_s, window="${spec.window === "rect" ? "boxcar" : spec.window === "blackman_harris" ? "blackmanharris" : spec.window}", nperseg=${nperseg}, noverlap=${noverlap}, nfft=${nperseg * spec.zero_pad_factor})`,
      `stft_power = np.abs(Zxx) ** 2`,
    );
  } else {
    opBlock.push(
      `# Berg-Luscher discrete topological charge Q(t) on mid-plane z-slice`,
      `m_plane = slab[:, :, :, slab.shape[3] // 2, :] if slab.ndim == 5 else slab`,
      `def berg_luscher_q(m):`,
      `    def tri(a, b, c):`,
      `        num = np.einsum("...i,...i->...", a, np.cross(b, c))`,
      `        den = 1.0 + np.einsum("...i,...i->...", a, b) + np.einsum("...i,...i->...", b, c) + np.einsum("...i,...i->...", c, a)`,
      `        return 2.0 * np.arctan2(num, den) / (4.0 * np.pi)`,
      `    return (tri(m[:-1, :-1], m[1:, :-1], m[1:, 1:]) + tri(m[:-1, :-1], m[1:, 1:], m[:-1, 1:])).sum()`,
      `q_t = np.array([berg_luscher_q(frame) for frame in m_plane])`,
    );
  }

  return [
    `# Fullmag Control Room — Reproducible ${format.toUpperCase()} Trajectory Postprocessing`,
    isH5 ? `import h5py` : `import zarr`,
    `import numpy as np`,
    `from scipy.signal import windows`,
    ``,
    isH5
      ? `f = h5py.File(${JSON.stringify(spec.path)}, "r")`
      : `root = zarr.open(${JSON.stringify(spec.path)}, mode="r")`,
    isH5
      ? `m_t = f[${JSON.stringify(arrayName)}]`
      : `m_t = root[${JSON.stringify(arrayName)}]`,
    ...tSliceLines,
    roiSlice,
    `sig = ${compExpr}`,
    `nt = len(sig)`,
    baseLines,
    `w = ${winExpr}`,
    ...opBlock,
  ].join("\n");
}
