"use client";

import { useCallback, useContext, useRef, useSyncExternalStore } from "react";

import { normalizeControlRoomApiBase } from "@/kernel/api/apiRuntimeTarget";
import { KernelContext } from "@/kernel/KernelContext";

import {
  analysisContextStore,
  buildDerivedDatasetOwnerKey,
  createAnalysisPersistenceAdapter,
  DEFAULT_FOLDER_BATCH_CONCURRENCY,
  derivedDatasetRegistry,
  generateFolderBatchPythonScript,
  openAnalyzeForSource,
  resolvePersistenceScopeForSource,
  runFolderBatchRecipe,
  type ActiveResultFieldPlane,
  type ActiveResultFieldRef,
  type AnalysisContextStore,
  type AnalysisPersistenceAdapter,
  type AnalysisPersistenceAdapterDeps,
  type AnalysisSource,
  type DerivedDataset,
  type DerivedDatasetRegistry,
  type FolderBatchAggregationMode,
  type FolderBatchAnalysisSource,
  type FolderBatchProgress,
  type FolderBatchRecipeSpec,
  type FolderBatchRunResult,
  type OpenAnalyzeForSourceDeps,
  type OpenAnalyzeForSourceInput,
  type OpenAnalyzeForSourceOutcome,
  type SavedAnalysisRecord,
  type StandaloneFileAnalysisSource,
} from "@/kernel/analysis";
import type { ModeScalarRepresentation } from "@/shared/domain/analysis/modeDiagnostics";
import {
  createTrajectoryPostprocessingClient,
  generateTrajectoryPythonScript,
  inferTrajectoryFormat,
  type ControlRoomApiTargetLike,
  type PostprocessDeviceInfo,
  type TrajectoryFileSummary,
  type TrajectoryFolderScanResponse,
  type TrajectoryInspectResponse,
  type TrajectoryModeSlice2D,
  type TrajectoryModeVolume3D,
  type TrajectoryPipelineSpec,
  type TrajectoryPostprocessResult,
  type TrajectoryPostprocessingClient,
  type TrajectoryPostprocessingClientOptions,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import {
  compatibleModulesForTrajectoryOperation,
  mapOperationToDatasetKind,
  POSTPROCESS_MODULE_ID,
} from "./postprocessMetadata";

const UNICODE_MINUS = "\u2212";
const THIN_SPACE = "\u2009";

export function formatScientificNumber(
  value: number,
  fractionDigits = 2,
): string {
  if (!Number.isFinite(value)) return "—";
  const rounded = Math.abs(value) < 1e-15 ? 0 : value;
  const raw = rounded.toFixed(fractionDigits);
  return raw.startsWith("-") ? `${UNICODE_MINUS}${raw.slice(1)}` : raw;
}

export function formatWithUnit(
  value: number,
  unit: string,
  fractionDigits = 2,
): string {
  if (!Number.isFinite(value)) return "—";
  return `${formatScientificNumber(value, fractionDigits)}${THIN_SPACE}${unit}`;
}

export function formatFrequencyGHz(hz: number | null | undefined): string {
  if (hz == null || !Number.isFinite(hz)) return "—";
  return formatWithUnit(hz * 1e-9, "GHz", 2);
}

export function formatTimeNs(seconds: number | null | undefined): string {
  if (seconds == null || !Number.isFinite(seconds)) return "—";
  return formatWithUnit(seconds * 1e9, "ns", 3);
}

export function formatDtPs(dtS: number | null | undefined): string {
  if (dtS == null || !Number.isFinite(dtS)) return "—";
  return formatWithUnit(dtS * 1e12, "ps", 2);
}

export function formatKMaxRadPerUm(kMaxRadPerM: number | null | undefined): string {
  if (kMaxRadPerM == null || !Number.isFinite(kMaxRadPerM)) return "—";
  return formatWithUnit(kMaxRadPerM * 1e-6, "rad/µm", 1);
}

export function formatByteSize(bytes: number | null | undefined): string {
  if (bytes == null || !Number.isFinite(bytes) || bytes < 0) return "—";
  if (bytes < 1024) return `${Math.round(bytes)}${THIN_SPACE}B`;
  if (bytes < 1024 * 1024) {
    return formatWithUnit(bytes / 1024, "KiB", 1);
  }
  if (bytes < 1024 * 1024 * 1024) {
    return formatWithUnit(bytes / (1024 * 1024), "MiB", 1);
  }
  return formatWithUnit(bytes / (1024 * 1024 * 1024), "GiB", 2);
}

export function formatShapeTuple(shape: readonly number[] | null | undefined): string {
  if (!shape || shape.length === 0) return "—";
  return shape.join(" × ");
}

export function formatRoiBoxSummary(
  roiBox: readonly [number, number, number, number] | null | undefined,
): string {
  if (!roiBox) return "Full domain";
  return `x: [${Math.floor(roiBox[0])}, ${Math.floor(roiBox[1])}) · y: [${Math.floor(roiBox[2])}, ${Math.floor(roiBox[3])})`;
}

export function basenameOfPath(filePath: string): string {
  const trimmed = filePath.replace(/[\\/]+$/, "");
  const idx = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  return idx >= 0 ? trimmed.slice(idx + 1) : trimmed;
}

export function normalizeRoiBox(
  roiBox: readonly [number, number, number, number] | null | undefined,
): [number, number, number, number] | null {
  if (!roiBox) return null;
  const x0 = Math.max(0, Math.floor(roiBox[0]));
  const x1 = Math.max(x0 + 1, Math.floor(roiBox[1]));
  const y0 = Math.max(0, Math.floor(roiBox[2]));
  const y1 = Math.max(y0 + 1, Math.floor(roiBox[3]));
  return [x0, x1, y0, y1];
}

export function parseSweepValueInput(raw: string): number | string {
  const trimmed = raw.trim();
  if (trimmed.length === 0) return "";
  const num = Number(trimmed);
  return Number.isFinite(num) ? num : trimmed;
}

export function isActiveSimulationPartialSource(
  source: AnalysisSource | null,
): boolean {
  return (
    source?.kind === "active-study" &&
    (source.status === "running" || source.status === "partial")
  );
}

function mapSliceComponentToFieldRefComponent(
  comp?: string | null,
): ActiveResultFieldRef["component"] {
  switch (comp) {
    case "mx":
    case "x":
      return "x";
    case "my":
    case "y":
      return "y";
    case "mz":
    case "z":
      return "z";
    case "transverse_1":
    case "e1":
      return "transverse_1";
    case "transverse_2":
    case "e2":
      return "transverse_2";
    default:
      return "dominant";
  }
}

export function buildTrajectoryModeSliceFieldRef(params: {
  readonly sourceId: string;
  readonly path: string;
  readonly cacheKey: string;
  readonly modeSlice2D: TrajectoryModeSlice2D;
  readonly modeVolume3D?: TrajectoryModeVolume3D;
  readonly payloadLeaseId: string;
  readonly label?: string;
  readonly representation?: ModeScalarRepresentation;
  readonly showNodes?: boolean;
  readonly showArrows?: boolean;
  readonly plane?: ActiveResultFieldPlane;
  readonly sliceFraction?: number;
  readonly modeIndex?: number;
}): ActiveResultFieldRef {
  const freqLabel = formatFrequencyGHz(params.modeSlice2D.focus_frequency_hz);
  return {
    id: `trajectory-mode-slice:${params.cacheKey}:${Math.round(params.modeSlice2D.focus_frequency_hz)}`,
    sourceId: params.sourceId,
    sourceKind: "trajectory-mode-slice",
    discretization: "trajectory",
    label: params.label ?? `${basenameOfPath(params.path)} · Mode @ ${freqLabel}`,
    datasetId: `derived:${params.cacheKey}`,
    frequencyHz: params.modeSlice2D.focus_frequency_hz,
    modeIndex: params.modeIndex,
    payloadLeaseId: params.payloadLeaseId,
    modeSlice2D: params.modeSlice2D,
    ...(params.modeVolume3D ? { modeVolume3D: params.modeVolume3D } : {}),
    representation: params.representation ?? "amplitude",
    component: mapSliceComponentToFieldRefComponent(params.modeSlice2D.component),
    // Time-domain mode extraction uses forward DFT exp(-i*omega*t), so physical time evolution is Re[m_tilde * exp(+i*omega*t)].
    phasorConvention: "exp_plus_i_omega_t",
    showNodes: params.showNodes ?? true,
    showArrows: params.showArrows ?? Boolean(params.modeVolume3D),
    plane: params.plane ?? "xy",
    sliceFraction: params.sliceFraction ?? 0.5,
  };
}

export function createDefaultTrajectorySpec(
  path = "",
  roiBox?: readonly [number, number, number, number] | null,
): TrajectoryPipelineSpec {
  return {
    path,
    array_name: null,
    t_start_s: null,
    t_end_s: null,
    frame_start: null,
    frame_end: null,
    baseline: "initial",
    reference_m0_path: null,
    detrend: "none",
    roi_crop_absorber: true,
    roi_box: normalizeRoiBox(roiBox),
    z_range: null,
    strides: null,
    downsample_shape: null,
    window: "hann",
    window_param: null,
    remove_dc_bin: false,
    f_min_hz: null,
    f_max_hz: null,
    zero_pad_factor: 2,
    component: "mz",
    fft_method: "coherent_mean",
    operation: "temporal_fft",
    axis_angle_deg: 0,
    focus_frequency_hz: null,
    focus_frequencies_hz: [],
    extract_mode_3d: false,
    space_window: "rect",
    space_window_param: null,
    k_zero_pad_factor: 1,
    orth_avg_mode: "coherent_magnetization",
    fold_period_m: null,
    fold_agg: "sum",
    apply_als_baseline: false,
    als_lambda: null,
    als_p: null,
    compute_device: "auto",
    vram_budget_mb: null,
    persist_to_results: true,
    stft_window_samples: 64,
    stft_hop_samples: 16,
    absorber_margin_cells: 6,
  };
}

function forFemNodalTrajectory(spec: TrajectoryPipelineSpec): TrajectoryPipelineSpec {
  return {
    ...spec,
    roi_box: null,
    z_range: null,
    roi_crop_absorber: false,
    downsample_shape: null,
    strides: spec.strides ? [spec.strides[0], 1, 1, 1] : null,
  };
}

export interface PostprocessWorkspaceState {
  readonly availableTrajectories: readonly TrajectoryFileSummary[];
  readonly listLoading: boolean;
  readonly listError: string | null;
  readonly selectedTrajectoryPath: string | null;
  readonly inspectLoading: boolean;
  readonly inspectError: string | null;
  readonly inspectMeta: TrajectoryInspectResponse | null;
  readonly inspectElapsedMs: number | null;
  readonly deviceInfo: PostprocessDeviceInfo | null;
  readonly spec: TrajectoryPipelineSpec;
  readonly runningSingle: boolean;
  readonly runSingleError: string | null;
  readonly lastSingleResult: TrajectoryPostprocessResult | null;
  readonly lastSingleSpec: TrajectoryPipelineSpec | null;
  readonly lastSingleDerivedDatasetId: string | null;
  readonly selectedPeakIndex: number | null;
  readonly folderScanPathInput: string;
  readonly folderScanRecursive: boolean;
  readonly folderScanning: boolean;
  readonly folderScanError: string | null;
  readonly folderScanResult: TrajectoryFolderScanResponse | null;
  readonly batchAggregationMode: FolderBatchAggregationMode;
  readonly batchConcurrency: number;
  readonly batchSweepParamName: string;
  readonly batchSweepParamUnit: string;
  readonly batchMemberValues: readonly string[];
  readonly batchRunning: boolean;
  readonly batchProgress: FolderBatchProgress | null;
  readonly batchError: string | null;
  readonly lastBatchResult: FolderBatchRunResult | null;
  readonly savedRecipes: readonly SavedAnalysisRecord[];
  readonly savingRecipe: boolean;
  readonly recipeStatusMessage: string | null;
  readonly copyStatusMessage: string | null;
}

export const DEFAULT_POSTPROCESS_WORKSPACE_STATE: PostprocessWorkspaceState = {
  availableTrajectories: [],
  listLoading: false,
  listError: null,
  selectedTrajectoryPath: null,
  inspectLoading: false,
  inspectError: null,
  inspectMeta: null,
  inspectElapsedMs: null,
  deviceInfo: null,
  spec: createDefaultTrajectorySpec(),
  runningSingle: false,
  runSingleError: null,
  lastSingleResult: null,
  lastSingleSpec: null,
  lastSingleDerivedDatasetId: null,
  selectedPeakIndex: null,
  folderScanPathInput: "",
  folderScanRecursive: false,
  folderScanning: false,
  folderScanError: null,
  folderScanResult: null,
  batchAggregationMode: "sweep-map",
  batchConcurrency: DEFAULT_FOLDER_BATCH_CONCURRENCY,
  batchSweepParamName: "H",
  batchSweepParamUnit: "mT",
  batchMemberValues: [],
  batchRunning: false,
  batchProgress: null,
  batchError: null,
  lastBatchResult: null,
  savedRecipes: [],
  savingRecipe: false,
  recipeStatusMessage: null,
  copyStatusMessage: null,
};

export interface PostprocessWorkspaceDeps {
  readonly analysisContext?: AnalysisContextStore;
  readonly derivedRegistry?: DerivedDatasetRegistry;
  readonly client?: TrajectoryPostprocessingClient;
  readonly clientOptions?: TrajectoryPostprocessingClientOptions;
  readonly persistenceFactory?: (
    source: AnalysisSource | null,
  ) => AnalysisPersistenceAdapter;
  readonly persistenceDeps?: AnalysisPersistenceAdapterDeps;
  readonly hasLiveSession?: () => boolean;
  readonly openAnalyze?: (
    input: OpenAnalyzeForSourceInput,
  ) => Promise<OpenAnalyzeForSourceOutcome>;
  readonly openAnalyzeDeps?: OpenAnalyzeForSourceDeps;
  readonly nowMs?: () => number;
}

type WorkspaceListener = () => void;

function errorMessage(error: unknown): string {
  if (error instanceof Error && error.message.trim().length > 0) {
    return error.message;
  }
  return String(error);
}

function buildEffectiveSourceForSingle(
  activeSource: AnalysisSource | null,
  path: string,
): AnalysisSource {
  const makeStandalone = (): StandaloneFileAnalysisSource => ({
    kind: "standalone-file",
    id: `standalone-file:${path}`,
    path,
    format: inferTrajectoryFormat(path),
    label: basenameOfPath(path) || "Trajectory",
  });
  if (!activeSource) return makeStandalone();
  if (activeSource.kind === "standalone-file") {
    return activeSource.path === path ? activeSource : makeStandalone();
  }
  if (activeSource.kind === "folder-batch") {
    const normPath = path.replace(/\\/g, "/");
    const normRoot = activeSource.rootPath.replace(/\\/g, "/").replace(/\/+$/, "");
    const belongs =
      activeSource.memberPaths.includes(path) ||
      (normRoot.length > 0 && normPath.startsWith(`${normRoot}/`));
    return belongs ? activeSource : makeStandalone();
  }
  const normPath = path.replace(/\\/g, "/");
  if (activeSource.kind === "saved-run" && activeSource.folderPath) {
    const normFolder = activeSource.folderPath.replace(/\\/g, "/").replace(/\/+$/, "");
    if (normFolder.length > 0 && normPath.startsWith(`${normFolder}/`)) {
      return activeSource;
    }
  }
  const segments = normPath.split("/").filter((s) => s.length > 0);
  const runId = activeSource.runId.trim();
  if (
    runId.length > 0 &&
    segments.some(
      (seg) =>
        seg === runId ||
        seg.startsWith(`${runId}_`) ||
        seg.startsWith(`${runId}.`) ||
        seg.startsWith(`${runId}-`),
    )
  ) {
    return activeSource;
  }
  const foreignRunSegment = segments.find((seg) => /^run[-_]/i.test(seg) && seg !== runId);
  if (foreignRunSegment) {
    return makeStandalone();
  }
  return activeSource;
}

const objectIdentityIds = new WeakMap<object, number>();
let nextObjectIdentityId = 1;

function getObjectIdentityId(value: object | null | undefined): number {
  if (!value) return 0;
  const existing = objectIdentityIds.get(value);
  if (existing !== undefined) return existing;
  const assigned = nextObjectIdentityId++;
  objectIdentityIds.set(value, assigned);
  return assigned;
}

interface PostprocessWorkspaceOwnerToken {
  readonly ownerGeneration: number;
  readonly workspaceOwnerKey: string;
  readonly runtimeApi: ControlRoomApiTargetLike | null;
  readonly analysisContext: AnalysisContextStore;
  readonly sourceGenerationKey: string;
}

function createLinkedAbortController(externalSignal?: AbortSignal): {
  readonly controller: AbortController;
  readonly cleanup: () => void;
} {
  const controller = new AbortController();
  if (!externalSignal) {
    return { controller, cleanup: () => {} };
  }
  const onExternalAbort = () => controller.abort(externalSignal.reason);
  if (externalSignal.aborted) {
    controller.abort(externalSignal.reason);
    return { controller, cleanup: () => {} };
  }
  externalSignal.addEventListener("abort", onExternalAbort, { once: true });
  return {
    controller,
    cleanup: () => {
      externalSignal.removeEventListener("abort", onExternalAbort);
    },
  };
}

function sourceGenerationKeyOf(source: AnalysisSource | null): string {
  if (!source) return "__none__";
  if (source.kind === "folder-batch") {
    return `${source.id}#${source.discoveryRevision}`;
  }
  return source.id;
}

export class PostprocessWorkspaceController {
  private state: PostprocessWorkspaceState;
  private readonly listeners = new Set<WorkspaceListener>();
  private readonly deps: PostprocessWorkspaceDeps;
  private runtimeApi: ControlRoomApiTargetLike | null = null;
  private runtimeApiSessionUnsubscribe: (() => void) | null = null;
  private runtimeApiSessionScopeUnsubscribe: (() => void) | null = null;
  private runtimeAnalysisContext: AnalysisContextStore | null = null;
  private runtimeDerivedRegistry: DerivedDatasetRegistry | null = null;
  private lastBoundOwnerKey = "default";
  private ownerGeneration = 0;
  private activeListAbortController: AbortController | null = null;
  private activeInspectAbortController: AbortController | null = null;
  private activeSingleAbortController: AbortController | null = null;
  private activeFolderScanAbortController: AbortController | null = null;
  private activeBatchAbortController: AbortController | null = null;
  private activeRecipeAbortController: AbortController | null = null;
  private listRevision = 0;
  private inspectRevision = 0;
  private singleRunRevision = 0;
  private folderScanRevision = 0;
  private batchRevision = 0;
  private recipeRevision = 0;

  constructor(
    deps: PostprocessWorkspaceDeps = {},
    initialPatch?: Partial<PostprocessWorkspaceState>,
  ) {
    this.deps = deps;
    this.state = {
      ...DEFAULT_POSTPROCESS_WORKSPACE_STATE,
      ...initialPatch,
    };
    this.lastBoundOwnerKey = this.computeWorkspaceOwnerKey(
      this.runtimeApi,
      this.getContextStore(),
    );
  }

  get(): PostprocessWorkspaceState {
    return this.state;
  }

  getSnapshot(): PostprocessWorkspaceState {
    return this.state;
  }

  subscribe(listener: WorkspaceListener): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  getWorkspaceOwnerKey(): string {
    return this.computeWorkspaceOwnerKey(this.runtimeApi, this.getContextStore());
  }

  getDerivedDatasetOwnerKey(): string | undefined {
    const effectiveApi = this.runtimeApi ?? this.deps.clientOptions?.api ?? null;
    return buildDerivedDatasetOwnerKey({
      api: effectiveApi,
      apiBaseUrl: this.deps.clientOptions?.baseUrl,
      sessionId: this.deps.clientOptions?.sessionId,
      sessionScopeKey: this.deps.clientOptions?.sessionScopeKey,
    });
  }

  private computeWorkspaceOwnerKey(
    api: ControlRoomApiTargetLike | null,
    contextStore: AnalysisContextStore,
  ): string {
    const effectiveApi = api ?? this.deps.clientOptions?.api ?? null;
    const rawBaseUrl = effectiveApi?.getBaseUrl?.() ?? this.deps.clientOptions?.baseUrl ?? null;
    const normalizedBase = rawBaseUrl
      ? (normalizeControlRoomApiBase(rawBaseUrl) ?? rawBaseUrl.trim())
      : null;
    const apiId = getObjectIdentityId(effectiveApi);
    const rawSessionId =
      this.deps.clientOptions?.sessionId ?? effectiveApi?.getActiveSessionId?.() ?? null;
    const normalizedSession = rawSessionId?.trim() || null;
    const rawSessionScopeKey =
      this.deps.clientOptions?.sessionScopeKey ?? effectiveApi?.getSessionScopeKey?.() ?? null;
    const normalizedScope = rawSessionScopeKey?.trim() || null;
    const ctxId = contextStore === analysisContextStore ? 0 : getObjectIdentityId(contextStore);
    if (
      effectiveApi === null &&
      !normalizedBase &&
      !normalizedSession &&
      !normalizedScope &&
      ctxId === 0
    ) {
      return "default";
    }
    return `ws:api=${apiId}:base=${encodeURIComponent(normalizedBase ?? "local")}:session=${encodeURIComponent(normalizedSession ?? "none")}:scope=${encodeURIComponent(normalizedScope ?? "none")}:ctx=${ctxId}`;
  }

  private captureOwnerToken(): PostprocessWorkspaceOwnerToken {
    const analysisContext = this.getContextStore();
    return {
      ownerGeneration: this.ownerGeneration,
      workspaceOwnerKey: this.computeWorkspaceOwnerKey(this.runtimeApi, analysisContext),
      runtimeApi: this.runtimeApi,
      analysisContext,
      sourceGenerationKey: sourceGenerationKeyOf(analysisContext.get().activeSource),
    };
  }

  private isOwnerCurrent(token: PostprocessWorkspaceOwnerToken): boolean {
    const currentContext = this.getContextStore();
    return (
      this.ownerGeneration === token.ownerGeneration &&
      this.runtimeApi === token.runtimeApi &&
      currentContext === token.analysisContext &&
      this.computeWorkspaceOwnerKey(this.runtimeApi, currentContext) === token.workspaceOwnerKey
    );
  }

  private abortAllInFlightOperations(reason: string): void {
    this.ownerGeneration += 1;
    this.listRevision += 1;
    this.inspectRevision += 1;
    this.singleRunRevision += 1;
    this.folderScanRevision += 1;
    this.batchRevision += 1;
    this.recipeRevision += 1;

    const controllers = [
      this.activeListAbortController,
      this.activeInspectAbortController,
      this.activeSingleAbortController,
      this.activeFolderScanAbortController,
      this.activeBatchAbortController,
      this.activeRecipeAbortController,
    ];
    this.activeListAbortController = null;
    this.activeInspectAbortController = null;
    this.activeSingleAbortController = null;
    this.activeFolderScanAbortController = null;
    this.activeBatchAbortController = null;
    this.activeRecipeAbortController = null;

    for (const ctrl of controllers) {
      if (ctrl && !ctrl.signal.aborted) {
        ctrl.abort(reason);
      }
    }
  }

  private resetWorkspaceOwnedState(): void {
    this.commit({
      ...DEFAULT_POSTPROCESS_WORKSPACE_STATE,
      spec: createDefaultTrajectorySpec(),
    });
  }

  private detachRuntimeApiSessionSubscription(): void {
    this.runtimeApiSessionUnsubscribe?.();
    this.runtimeApiSessionUnsubscribe = null;
    this.runtimeApiSessionScopeUnsubscribe?.();
    this.runtimeApiSessionScopeUnsubscribe = null;
  }

  private attachRuntimeApiSessionSubscription(api: ControlRoomApiTargetLike | null): void {
    this.detachRuntimeApiSessionSubscription();
    if (!api) return;
    const handleOwnerScopeTransition = (reason: string) => {
      if (this.runtimeApi !== api) return;
      const nextOwnerKey = this.computeWorkspaceOwnerKey(api, this.getContextStore());
      if (nextOwnerKey === this.lastBoundOwnerKey) return;
      this.lastBoundOwnerKey = nextOwnerKey;
      this.abortAllInFlightOperations(reason);
      this.resetWorkspaceOwnedState();
      this.syncFromAnalysisContext();
    };
    if (api.subscribeActiveSessionId) {
      this.runtimeApiSessionUnsubscribe = api.subscribeActiveSessionId(() => {
        handleOwnerScopeTransition("Postprocess active session switched");
      });
    }
    if (api.subscribeSessionScope) {
      this.runtimeApiSessionScopeUnsubscribe = api.subscribeSessionScope(() => {
        handleOwnerScopeTransition("Postprocess session scope changed");
      });
    }
  }

  reset(): void {
    this.abortAllInFlightOperations("Postprocess workspace reset");
    this.resetWorkspaceOwnedState();
  }

  setRuntimeApi(api: ControlRoomApiTargetLike | null): void {
    const nextOwnerKey = this.computeWorkspaceOwnerKey(api, this.getContextStore());
    if (this.runtimeApi === api && this.lastBoundOwnerKey === nextOwnerKey) {
      if (
        api !== null &&
        this.runtimeApiSessionUnsubscribe === null &&
        this.runtimeApiSessionScopeUnsubscribe === null
      ) {
        this.attachRuntimeApiSessionSubscription(api);
      }
      return;
    }
    const ownerChanged = this.lastBoundOwnerKey !== nextOwnerKey;
    const apiChanged = this.runtimeApi !== api;
    this.runtimeApi = api;
    this.lastBoundOwnerKey = nextOwnerKey;
    if (
      apiChanged ||
      (this.runtimeApiSessionUnsubscribe === null &&
        this.runtimeApiSessionScopeUnsubscribe === null)
    ) {
      this.attachRuntimeApiSessionSubscription(api);
    }
    if (ownerChanged) {
      this.abortAllInFlightOperations("Postprocess workspace switched");
      this.resetWorkspaceOwnedState();
      if (api !== null) {
        this.syncFromAnalysisContext();
      }
    }
  }

  clearRuntimeApiIf(api: ControlRoomApiTargetLike): void {
    if (this.runtimeApi === api) {
      this.detachRuntimeApiSessionSubscription();
      this.abortAllInFlightOperations("Postprocess workspace unbound");
      this.runtimeApi = null;
      this.lastBoundOwnerKey = this.computeWorkspaceOwnerKey(null, this.getContextStore());
      this.resetWorkspaceOwnedState();
    }
  }

  setDerivedRegistry(registry: DerivedDatasetRegistry | null): void {
    if (this.deps.derivedRegistry) return;
    this.runtimeDerivedRegistry = registry;
  }

  setAnalysisContext(store: AnalysisContextStore | null): void {
    if (this.deps.analysisContext) {
      return;
    }
    const nextContext = store ?? analysisContextStore;
    const nextOwnerKey = this.computeWorkspaceOwnerKey(this.runtimeApi, nextContext);
    if (
      (this.runtimeAnalysisContext ?? analysisContextStore) === nextContext &&
      this.lastBoundOwnerKey === nextOwnerKey
    ) {
      return;
    }
    const ownerChanged = this.lastBoundOwnerKey !== nextOwnerKey;
    this.runtimeAnalysisContext = store;
    this.lastBoundOwnerKey = nextOwnerKey;
    if (ownerChanged) {
      this.abortAllInFlightOperations("Postprocess analysis context switched");
      this.resetWorkspaceOwnedState();
      this.syncFromAnalysisContext();
    }
  }

  private getContextStore(): AnalysisContextStore {
    return this.deps.analysisContext ?? this.runtimeAnalysisContext ?? analysisContextStore;
  }

  private getDerivedRegistry(): DerivedDatasetRegistry {
    return this.deps.derivedRegistry ?? this.runtimeDerivedRegistry ?? derivedDatasetRegistry;
  }

  private getClient(): TrajectoryPostprocessingClient {
    if (this.deps.client) return this.deps.client;
    const activeSource = this.getContextStore().get().activeSource;
    const activeStudySessionId =
      activeSource?.kind === "active-study" &&
      activeSource.sessionId.trim().length > 0 &&
      activeSource.sessionId.trim() !== "current"
        ? activeSource.sessionId.trim()
        : undefined;
    const sessionScopeKey =
      this.deps.clientOptions?.sessionScopeKey?.trim() ||
      this.runtimeApi?.getSessionScopeKey?.()?.trim() ||
      null;
    return createTrajectoryPostprocessingClient({
      ...(this.runtimeApi ? { api: this.runtimeApi } : {}),
      ...(activeStudySessionId ? { sessionId: activeStudySessionId } : {}),
      ...(sessionScopeKey ? { sessionScopeKey } : {}),
      sessionless: !this.isLiveSession(),
      fallbackToLocal: false,
      ...this.deps.clientOptions,
    });
  }

  private isLiveSession(): boolean {
    if (this.deps.hasLiveSession) {
      return this.deps.hasLiveSession();
    }
    return this.getContextStore().get().activeSource?.kind === "active-study";
  }

  private getPersistenceAdapter(
    source: AnalysisSource | null,
    explicitClient?: TrajectoryPostprocessingClient,
  ): AnalysisPersistenceAdapter {
    if (this.deps.persistenceFactory) {
      return this.deps.persistenceFactory(source);
    }
    const scope = resolvePersistenceScopeForSource(source, this.isLiveSession());
    return createAnalysisPersistenceAdapter(scope, {
      client: explicitClient ?? this.getClient(),
      ...this.deps.persistenceDeps,
    });
  }

  private nowMs(): number {
    if (this.deps.nowMs) return this.deps.nowMs();
    if (typeof performance !== "undefined" && typeof performance.now === "function") {
      return performance.now();
    }
    return Date.now();
  }

  private commit(next: PostprocessWorkspaceState): void {
    this.state = next;
    for (const listener of this.listeners) {
      listener();
    }
  }

  /**
   * Synchronizes local workspace state when `analysisContextStore.activeSource`
   * or `analysisContextStore.focus.roiBox` changes externally (e.g., Space → Plot brush).
   */
  syncFromAnalysisContext(): void {
    const ctx = this.getContextStore().get();
    const nextPatch: Partial<{ -readonly [K in keyof PostprocessWorkspaceState]: PostprocessWorkspaceState[K] }> = {};

    const contextRoi = normalizeRoiBox(ctx.focus?.roiBox);
    const currentRoi = this.state.spec.roi_box ?? null;
    const roiChanged =
      (contextRoi === null) !== (currentRoi === null) ||
      (contextRoi !== null &&
        currentRoi !== null &&
        (contextRoi[0] !== currentRoi[0] ||
          contextRoi[1] !== currentRoi[1] ||
          contextRoi[2] !== currentRoi[2] ||
          contextRoi[3] !== currentRoi[3]));
    if (roiChanged) {
      nextPatch.spec = {
        ...this.state.spec,
        roi_box: contextRoi,
      };
    }

    const contextFreqHz = ctx.focus?.frequencyHz;
    if (
      typeof contextFreqHz === "number" &&
      Number.isFinite(contextFreqHz) &&
      contextFreqHz > 0 &&
      Math.abs((this.state.spec.focus_frequency_hz ?? -1) - contextFreqHz) > 1e3
    ) {
      nextPatch.spec = {
        ...(nextPatch.spec ?? this.state.spec),
        focus_frequency_hz: contextFreqHz,
      };
    }

    const contextTimeWindow = ctx.focus?.timeWindowS;
    if (
      Array.isArray(contextTimeWindow) &&
      contextTimeWindow.length === 2 &&
      Number.isFinite(contextTimeWindow[0]) &&
      Number.isFinite(contextTimeWindow[1]) &&
      contextTimeWindow[1] > contextTimeWindow[0]
    ) {
      const [loS, hiS] = contextTimeWindow;
      if (
        this.state.spec.t_start_s !== loS ||
        this.state.spec.t_end_s !== hiS
      ) {
        nextPatch.spec = {
          ...(nextPatch.spec ?? this.state.spec),
          t_start_s: loS,
          t_end_s: hiS,
        };
      }
    }

    const source = ctx.activeSource;
    if (source?.kind === "standalone-file") {
      if (this.state.selectedTrajectoryPath !== source.path) {
        nextPatch.selectedTrajectoryPath = source.path;
        nextPatch.spec = {
          ...(nextPatch.spec ?? this.state.spec),
          path: source.path,
          array_name: source.arrayName ?? this.state.spec.array_name ?? null,
        };
      }
    } else if (source?.kind === "folder-batch") {
      if (this.state.folderScanPathInput !== source.rootPath) {
        nextPatch.folderScanPathInput = source.rootPath;
      }
      const nextParamName = source.sweepParameter?.name ?? this.state.batchSweepParamName;
      const nextParamUnit = source.sweepParameter?.unit ?? this.state.batchSweepParamUnit;
      const nextMemberValues = source.memberPaths.map((_, idx) => {
        const val = source.sweepParameter?.values[idx];
        return val !== undefined ? String(val) : String(idx);
      });
      const memberValuesDiffer =
        nextMemberValues.length !== this.state.batchMemberValues.length ||
        nextMemberValues.some((v, idx) => v !== this.state.batchMemberValues[idx]);

      if (
        nextParamName !== this.state.batchSweepParamName ||
        nextParamUnit !== this.state.batchSweepParamUnit ||
        memberValuesDiffer
      ) {
        nextPatch.batchSweepParamName = nextParamName;
        nextPatch.batchSweepParamUnit = nextParamUnit;
        nextPatch.batchMemberValues = nextMemberValues;
      }
      const firstMember = source.memberPaths[0] ?? null;
      if (
        firstMember &&
        (!this.state.selectedTrajectoryPath ||
          !source.memberPaths.includes(this.state.selectedTrajectoryPath))
      ) {
        nextPatch.selectedTrajectoryPath = firstMember;
        nextPatch.spec = {
          ...(nextPatch.spec ?? this.state.spec),
          path: firstMember,
        };
      }
    }

    if (Object.keys(nextPatch).length > 0) {
      this.commit({ ...this.state, ...nextPatch });
    }
  }

  async refreshTrajectoryList(signal?: AbortSignal): Promise<readonly TrajectoryFileSummary[]> {
    this.activeListAbortController?.abort("Superseded by newer trajectory list refresh");
    const { controller, cleanup } = createLinkedAbortController(signal);
    this.activeListAbortController = controller;
    const listRev = ++this.listRevision;
    const ownerToken = this.captureOwnerToken();
    const pinnedClient = this.getClient();

    this.commit({ ...this.state, listLoading: true, listError: null });
    try {
      const response = await pinnedClient.listTrajectories({ signal: controller.signal });
      if (
        !this.isOwnerCurrent(ownerToken) ||
        this.listRevision !== listRev ||
        controller.signal.aborted
      ) {
        return [];
      }

      const trajectories = response.trajectories ?? [];
      const activeSource = this.getContextStore().get().activeSource;
      const currentSelected = this.state.selectedTrajectoryPath;
      const selectedStillInList =
        currentSelected !== null &&
        trajectories.some((item) => item.path === currentSelected);

      // P1-09: Only auto-select a trajectory that provably belongs to the active source's
      // run or folder; never silently adopt an unrelated run's trajectory by mtime alone.
      const findOwnedTrajectory = (): TrajectoryFileSummary | null => {
        if (!activeSource) return trajectories[0] ?? null;
        if (activeSource.kind === "standalone-file") {
          return trajectories.find((item) => item.path === activeSource.path) ?? null;
        }
        if (activeSource.kind === "folder-batch") {
          return (
            trajectories.find(
              (item) =>
                item.path.startsWith(activeSource.rootPath) ||
                activeSource.memberPaths.includes(item.path),
            ) ?? null
          );
        }
        const runId = activeSource.runId?.trim() ?? "";
        const folderPath = activeSource.kind === "saved-run" ? activeSource.folderPath?.trim() : "";
        if (folderPath) {
          const byFolder = trajectories.find((item) => item.path.startsWith(folderPath));
          if (byFolder) return byFolder;
        }
        if (runId && runId !== "current" && runId !== "run:current") {
          return (
            trajectories.find(
              (item) =>
                item.run_id === runId ||
                item.path.includes(`/${runId}/`) ||
                item.path.endsWith(`/${runId}`),
            ) ?? null
          );
        }
        return trajectories[0] ?? null;
      };

      const selected = selectedStillInList
        ? currentSelected
        : (findOwnedTrajectory()?.path ?? null);

      const currentSpecPath = this.state.spec.path.trim();
      const specMatchesActiveStandalone =
        activeSource?.kind === "standalone-file" &&
        activeSource.path === currentSpecPath;
      const specPathStillValid =
        currentSpecPath.length > 0 &&
        (trajectories.some((item) => item.path === currentSpecPath) ||
          specMatchesActiveStandalone);
      const nextSpec = specPathStillValid
        ? this.state.spec
        : { ...this.state.spec, path: selected ?? "" };
      const selectionReplaced = selected !== currentSelected;

      this.commit({
        ...this.state,
        availableTrajectories: trajectories,
        listLoading: false,
        listError: null,
        selectedTrajectoryPath: selected,
        ...(selectionReplaced
          ? {
              inspectMeta: null,
              inspectError: null,
              inspectElapsedMs: null,
            }
          : {}),
        spec: nextSpec,
      });
      return trajectories;
    } catch (error) {
      if (
        !this.isOwnerCurrent(ownerToken) ||
        this.listRevision !== listRev ||
        controller.signal.aborted
      ) {
        return [];
      }
      this.commit({
        ...this.state,
        listLoading: false,
        listError: errorMessage(error),
      });
      return [];
    } finally {
      cleanup();
      if (this.activeListAbortController === controller) {
        this.activeListAbortController = null;
      }
    }
  }

  async inspectTrajectoryPath(
    path: string,
    arrayName?: string | null,
    signal?: AbortSignal,
  ): Promise<TrajectoryInspectResponse | null> {
    const trimmed = path.trim();
    if (!trimmed) return null;

    this.activeInspectAbortController?.abort("Superseded by newer trajectory inspect");
    const { controller, cleanup } = createLinkedAbortController(signal);
    this.activeInspectAbortController = controller;
    const inspectRev = ++this.inspectRevision;
    const ownerToken = this.captureOwnerToken();
    const pinnedClient = this.getClient();

    const t0 = this.nowMs();
    this.commit({
      ...this.state,
      selectedTrajectoryPath: trimmed,
      inspectLoading: true,
      inspectError: null,
      spec: {
        ...this.state.spec,
        path: trimmed,
        ...(arrayName !== undefined ? { array_name: arrayName } : {}),
      },
    });
    try {
      const meta = await pinnedClient.inspectTrajectory(
        {
          path: trimmed,
          ...(arrayName ? { array_name: arrayName } : {}),
        },
        { signal: controller.signal },
      );
      if (
        !this.isOwnerCurrent(ownerToken) ||
        this.inspectRevision !== inspectRev ||
        controller.signal.aborted
      ) {
        return null;
      }
      const elapsedMs = Math.max(0.1, this.nowMs() - t0);
      const sameArray = this.state.inspectMeta?.path === meta.path &&
        this.state.inspectMeta?.selected_array === meta.selected_array;
      const currentSpec = this.state.spec;
      const fem = meta.axis_order === "fem_nodal";
      const operation = fem && currentSpec.operation !== "stft" ? "temporal_fft" : currentSpec.operation;
      const contextRoi = normalizeRoiBox(this.getContextStore().get().focus?.roiBox);
      const nextSpec: TrajectoryPipelineSpec = {
        ...currentSpec,
        operation,
        component: fem && !sameArray && currentSpec.component === "mz" ? "transverse" : currentSpec.component,
        path: trimmed,
        array_name: meta.selected_array,
        // The metadata preview may be decimated and therefore omit the final frame.
        t_start_s: sameArray ? currentSpec.t_start_s : null,
        t_end_s: sameArray ? currentSpec.t_end_s : null,
        frame_start: sameArray ? currentSpec.frame_start : null,
        frame_end: sameArray ? currentSpec.frame_end : null,
        roi_box: currentSpec.roi_box ?? contextRoi,
      };
      this.commit({
        ...this.state,
        selectedTrajectoryPath: trimmed,
        inspectLoading: false,
        inspectError: null,
        inspectMeta: meta,
        inspectElapsedMs: elapsedMs,
        deviceInfo: meta.device_info ?? this.state.deviceInfo,
        spec: fem ? forFemNodalTrajectory(nextSpec) : nextSpec,
      });
      return meta;
    } catch (error) {
      if (
        !this.isOwnerCurrent(ownerToken) ||
        this.inspectRevision !== inspectRev ||
        controller.signal.aborted
      ) {
        return null;
      }
      this.commit({
        ...this.state,
        inspectLoading: false,
        inspectError: errorMessage(error),
      });
      return null;
    } finally {
      cleanup();
      if (this.activeInspectAbortController === controller) {
        this.activeInspectAbortController = null;
      }
    }
  }

  updateSpec(patch: Partial<TrajectoryPipelineSpec>): void {
    const nextSpec: TrajectoryPipelineSpec = {
      ...this.state.spec,
      ...patch,
      ...(patch.roi_box !== undefined ? { roi_box: normalizeRoiBox(patch.roi_box) } : {}),
    };
    this.commit({
      ...this.state,
      spec: nextSpec,
      ...(patch.path !== undefined ? { selectedTrajectoryPath: patch.path } : {}),
    });

    if (patch.roi_box !== undefined) {
      this.getContextStore().patchFocus({ roiBox: nextSpec.roi_box ?? null });
    }
  }

  setRoiBox(roiBox: readonly [number, number, number, number] | null): void {
    this.updateSpec({ roi_box: normalizeRoiBox(roiBox) });
  }

  clearRoiBox(): void {
    this.setRoiBox(null);
  }

  async runSinglePipeline(options?: {
    readonly specOverride?: Partial<TrajectoryPipelineSpec>;
    readonly signal?: AbortSignal;
    readonly persistRecipe?: boolean;
  }): Promise<{
    readonly result: TrajectoryPostprocessResult;
    readonly derivedDataset: DerivedDataset;
  } | null> {
    const mergedSpec: TrajectoryPipelineSpec = {
      ...this.state.spec,
      ...(options?.specOverride ?? {}),
    };
    const effectivePath =
      mergedSpec.path.trim() ||
      this.state.selectedTrajectoryPath ||
      this.state.inspectMeta?.path ||
      "";
    if (!effectivePath) {
      this.commit({
        ...this.state,
        runSingleError: "Select a .zarr or .h5 trajectory before running the pipeline.",
      });
      return null;
    }

    const runSpec: TrajectoryPipelineSpec = {
      ...mergedSpec,
      path: effectivePath,
      roi_box: normalizeRoiBox(mergedSpec.roi_box),
    };

    const store = this.getContextStore();
    const activeSourceAtDispatch = store.get().activeSource;
    const scopedSpec = this.state.inspectMeta?.axis_order === "fem_nodal"
      ? forFemNodalTrajectory(runSpec)
      : runSpec;
    const finalSpec = activeSourceAtDispatch?.kind === "active-study" || options?.specOverride?.persist_to_results != null
      ? scopedSpec
      : { ...scopedSpec, persist_to_results: false };
    const persistRecipe = options?.persistRecipe ?? mergedSpec.persist_to_results;
    const pinnedSource = buildEffectiveSourceForSingle(activeSourceAtDispatch, effectivePath);
    const ownerToken = this.captureOwnerToken();
    const pinnedClient = this.getClient();
    const pinnedAdapter = this.getPersistenceAdapter(pinnedSource, pinnedClient);

    this.activeSingleAbortController?.abort("Superseded by newer single trajectory pipeline run");
    const { controller, cleanup } = createLinkedAbortController(options?.signal);
    this.activeSingleAbortController = controller;
    const runRevision = ++this.singleRunRevision;

    this.commit({
      ...this.state,
      spec: { ...finalSpec, persist_to_results: mergedSpec.persist_to_results },
      runningSingle: true,
      runSingleError: null,
    });

    try {
      const result = await pinnedClient.runTrajectoryPipeline(finalSpec, {
        signal: controller.signal,
      });

      // Drop late responses from a previous workspace/session owner BEFORE any
      // DerivedDatasetRegistry registration, AnalysisContextStore mutation, or recipe persistence.
      if (!this.isOwnerCurrent(ownerToken) || controller.signal.aborted) {
        return null;
      }

      const currentActiveSource = store.get().activeSource;
      const sourceStillCurrent =
        (activeSourceAtDispatch === null && currentActiveSource === null) ||
        currentActiveSource?.id === pinnedSource.id;

      if (activeSourceAtDispatch === null && currentActiveSource === null) {
        store.setActiveSource(pinnedSource, { preserveFocus: true });
      }

      const isSynthetic = result.synthetic_fallback === true;
      const datasetKind = mapOperationToDatasetKind(result.operation);
      const compatibleModules = isSynthetic
        ? ([POSTPROCESS_MODULE_ID] as const)
        : compatibleModulesForTrajectoryOperation(result.operation);
      const baseName = basenameOfPath(effectivePath) || "trajectory";
      const opTag =
        result.operation === "temporal_fft"
          ? "FFT"
          : result.operation === "dispersion_1d"
            ? "S(k, f)"
            : result.operation === "dispersion_3d"
              ? "3D S(k_x, k_y, f)"
              : result.operation === "stft"
                ? "STFT"
                : "Core Q(t)";

      const derivedOwnerKey =
        this.getDerivedDatasetOwnerKey() ??
        (ownerToken.workspaceOwnerKey !== "default" ? ownerToken.workspaceOwnerKey : undefined);
      const hasExplicitOwner = Boolean(derivedOwnerKey);
      const derivedDataset = this.getDerivedRegistry().register({
        ...(hasExplicitOwner
          ? {
              id: `derived:${derivedOwnerKey}:${result.cache_key}`,
              payloadLeaseId: `lease:${derivedOwnerKey}:${result.cache_key}`,
            }
          : {}),
        ...(derivedOwnerKey ? { ownerKey: derivedOwnerKey } : {}),
        cacheKey: result.cache_key,
        label: isSynthetic ? `${baseName} · ${opTag} (Synthetic preview)` : `${baseName} · ${opTag}`,
        parentSourceId: pinnedSource.id,
        parentSourceKind: pinnedSource.kind,
        datasetKind,
        compatibleModules,
        ...(isSynthetic ? { isSynthetic: true } : {}),
        recipe: {
          kind: "single-trajectory",
          spec: finalSpec,
        },
        hasSpatialModeSlice: Boolean(result.fem_nodal || result.mode_slice_2d),
        ...(result.persisted_artifact_path
          ? { persistedArtifactPath: result.persisted_artifact_path }
          : {}),
        payload: result,
      });

      const isLatestRun = this.singleRunRevision === runRevision;
      const initialPeakIndex = result.peaks.length > 0 ? 0 : null;

      if (isLatestRun && sourceStillCurrent) {
        if (!isSynthetic) {
          store.setActiveDerivedDatasetId(derivedDataset.id);
        }

        if (result.operation === "temporal_fft" && result.mode_slice_2d && !isSynthetic) {
          const modeVol = result.mode_volumes_3d?.[0];
          const modeFieldRef = buildTrajectoryModeSliceFieldRef({
            sourceId: pinnedSource.id,
            path: effectivePath,
            cacheKey: result.cache_key,
            modeSlice2D: result.mode_slice_2d,
            ...(modeVol ? { modeVolume3D: modeVol } : {}),
            payloadLeaseId: derivedDataset.payloadLeaseId,
            modeIndex: initialPeakIndex ?? 0,
          });
          store.setActiveResultFieldRef(modeFieldRef);
          store.patchFocus({
            datasetId: derivedDataset.id,
            frequencyHz: result.mode_slice_2d.focus_frequency_hz,
            roiBox: finalSpec.roi_box ?? null,
          });
        } else if (!isSynthetic) {
          if (result.fem_nodal && store.get().activeResultFieldRef?.sourceKind === "trajectory-mode-slice") {
            store.setActiveResultFieldRef(null);
          }
          store.patchFocus({
            datasetId: derivedDataset.id,
            roiBox: finalSpec.roi_box ?? null,
          });
        }
      }

      if (
        !isSynthetic &&
        persistRecipe &&
        this.isOwnerCurrent(ownerToken)
      ) {
        await this.saveRecipeInternal(
          pinnedSource,
          {
            recordId: `recipe:single:${result.cache_key}`,
            label: derivedDataset.label,
            schemaVersion: "analysis.postprocess.single.v1",
            payload: {
              kind: "single-trajectory",
              spec: finalSpec,
              derivedDatasetId: derivedDataset.id,
              datasetKind,
            },
          },
          {
            ownerToken,
            adapter: pinnedAdapter,
            commitToState: isLatestRun && sourceStillCurrent,
          },
        );
      }

      if (!this.isOwnerCurrent(ownerToken) || controller.signal.aborted) {
        return null;
      }

      if (this.singleRunRevision === runRevision && sourceStillCurrent) {
        this.commit({
          ...this.state,
          runningSingle: false,
          runSingleError: null,
          lastSingleResult: result,
          lastSingleSpec: finalSpec,
          lastSingleDerivedDatasetId: derivedDataset.id,
          selectedPeakIndex: initialPeakIndex,
        });
      } else if (this.singleRunRevision === runRevision) {
        this.commit({
          ...this.state,
          runningSingle: false,
        });
      }

      return { result, derivedDataset };
    } catch (error) {
      if (
        this.isOwnerCurrent(ownerToken) &&
        this.singleRunRevision === runRevision &&
        !controller.signal.aborted
      ) {
        this.commit({
          ...this.state,
          runningSingle: false,
          runSingleError: errorMessage(error),
        });
      }
      return null;
    } finally {
      cleanup();
      if (this.activeSingleAbortController === controller) {
        this.activeSingleAbortController = null;
      }
    }
  }

  private femModeRevision = 0;

  private async openFemMode(
    spec: TrajectoryPipelineSpec,
    frequencyHz: number,
    options: { signal?: AbortSignal; ensureSpatialPane?: boolean },
    peakIndex?: number,
  ): Promise<ActiveResultFieldRef | null> {
    const client = this.getClient();
    if (!client.fetchFemTrajectoryMode) return null;
    const owner = this.captureOwnerToken();
    const runRevision = this.singleRunRevision;
    const modeRevision = ++this.femModeRevision;
    const initialPath = this.state.spec.path;
    const initialArray = this.state.spec.array_name;
    const store = this.getContextStore();
    const source = buildEffectiveSourceForSingle(store.get().activeSource, spec.path);
    const existing = store.get().activeResultFieldRef;
    const current = () => this.isOwnerCurrent(owner) && modeRevision === this.femModeRevision &&
      runRevision === this.singleRunRevision && initialPath === this.state.spec.path &&
      initialArray === this.state.spec.array_name && !options.signal?.aborted &&
      (!store.get().activeSource || store.get().activeSource?.id === source.id);
    this.commit({ ...this.state, runSingleError: null });
    try {
      const mode = await client.fetchFemTrajectoryMode({
        ...forFemNodalTrajectory(spec),
        operation: "temporal_fft",
        focus_frequency_hz: frequencyHz,
        focus_frequencies_hz: [],
        persist_to_results: false,
      }, { signal: options.signal });
      if (!current()) return null;

      const id = `trajectory-fem-mode:${source.id}:${modeRevision}`;
      const leaseId = `lease:${owner.workspaceOwnerKey}:${id}`;
      this.getDerivedRegistry().putPayload(leaseId, mode);
      const fieldRef: ActiveResultFieldRef = {
        id,
        sourceId: source.id,
        sourceKind: "trajectory-mode-slice",
        discretization: "fem",
        label: `${basenameOfPath(spec.path)} · Mode @ ${formatFrequencyGHz(frequencyHz)}`,
        frequencyHz,
        modeIndex: peakIndex,
        payloadLeaseId: leaseId,
        representation: existing?.representation ?? "amplitude",
        component: existing?.discretization === "fem" ? existing.component : "dominant",
        phasorConvention: "exp_plus_i_omega_t",
        showNodes: existing?.showNodes ?? true,
        showArrows: existing?.showArrows ?? false,
        plane: existing?.plane ?? "xy",
        sliceFraction: existing?.sliceFraction ?? 0.5,
      };
      store.setActiveResultFieldRef(fieldRef);
      store.patchFocus({ frequencyHz, ...(peakIndex != null ? { pointIndex: peakIndex } : {}) });
      if (options.ensureSpatialPane !== false && store.get().splitMode === "solo") {
        store.setSplitMode("split-3d");
      }
      this.commit({
        ...this.state,
        ...(peakIndex != null ? { selectedPeakIndex: peakIndex } : {}),
        spec: { ...this.state.spec, focus_frequency_hz: frequencyHz },
      });
      return fieldRef;
    } catch (error) {
      if (current()) this.commit({ ...this.state, runSingleError: errorMessage(error) });
      return null;
    }
  }

  /**
   * Clicking a `temporal_fft` spectral peak loads its `TrajectoryModeSlice2D`
   * into `analysisContextStore.setActiveResultFieldRef(...)` and ensures the
   * 2D/3D spatial mode pane is visible.
   */
  async selectTemporalFftPeak(
    peakIndex: number,
    options?: {
      readonly signal?: AbortSignal;
      readonly ensureSpatialPane?: boolean;
    },
  ): Promise<ActiveResultFieldRef | null> {
    const last = this.state.lastSingleResult;
    if (!last || last.operation !== "temporal_fft" || last.synthetic_fallback || peakIndex < 0 || peakIndex >= last.peaks.length) {
      return null;
    }
    const peak = last.peaks[peakIndex]!;
    if (last.fem_nodal && this.state.lastSingleSpec) {
      if (this.state.lastSingleSpec.path !== this.state.spec.path ||
          this.state.lastSingleSpec.array_name !== this.state.spec.array_name) return null;
      return this.openFemMode(this.state.lastSingleSpec, peak.frequency_hz, options ?? {}, peakIndex);
    }
    const effectivePath = this.state.spec.path || this.state.selectedTrajectoryPath || "";
    const store = this.getContextStore();
    const pinnedSource = buildEffectiveSourceForSingle(store.get().activeSource, effectivePath);
    const ownerToken = this.captureOwnerToken();
    const pinnedClient = this.getClient();
    const runRevision = this.singleRunRevision;

    let modeSlice = last.mode_slice_2d;
    let modeVolume3D = last.mode_volumes_3d?.find(
      (v) => Math.abs(v.focus_frequency_hz - peak.frequency_hz) <= Math.max(1e6, 1e-4 * peak.frequency_hz),
    );
    let activeCacheKey = last.cache_key;
    let leaseId =
      (this.state.lastSingleDerivedDatasetId
        ? this.getDerivedRegistry().get(this.state.lastSingleDerivedDatasetId)?.payloadLeaseId
        : undefined) ?? `lease:${last.cache_key}`;

    const freqMatchesExisting =
      modeSlice != null &&
      Math.abs(modeSlice.focus_frequency_hz - peak.frequency_hz) <=
        Math.max(1e6, 1e-4 * peak.frequency_hz);

    if (!freqMatchesExisting && effectivePath) {
      const peakSpec: TrajectoryPipelineSpec = {
        ...this.state.spec,
        path: effectivePath,
        operation: "temporal_fft",
        focus_frequency_hz: peak.frequency_hz,
        focus_frequencies_hz: [],
      };
      try {
        const peakResult = await pinnedClient.runTrajectoryPipeline(peakSpec, {
          signal: options?.signal,
        });
        if (!this.isOwnerCurrent(ownerToken) || this.singleRunRevision !== runRevision) {
          return null;
        }
        if (peakResult.synthetic_fallback === true) {
          return null;
        }
        if (peakResult.mode_slice_2d) {
          modeSlice = peakResult.mode_slice_2d;
          modeVolume3D = peakResult.mode_volumes_3d?.[0] ?? modeVolume3D;
          activeCacheKey = peakResult.cache_key;
          leaseId =
            ownerToken.workspaceOwnerKey !== "default"
              ? `lease:${ownerToken.workspaceOwnerKey}:${peakResult.cache_key}:mode`
              : `lease:${peakResult.cache_key}:mode`;
          this.getDerivedRegistry().putPayload(leaseId, modeSlice);
        }
      } catch (error) {
        if (this.isOwnerCurrent(ownerToken) && this.singleRunRevision === runRevision) {
          this.commit({
            ...this.state,
            runSingleError: errorMessage(error),
          });
        }
      }
    }

    if (!modeSlice) {
      return null;
    }

    const currentActiveSource = store.get().activeSource;
    if (
      !this.isOwnerCurrent(ownerToken) ||
      this.singleRunRevision !== runRevision ||
      (currentActiveSource && currentActiveSource.id !== pinnedSource.id)
    ) {
      return null;
    }

    const existingRef = store.get().activeResultFieldRef;
    const fieldRef = buildTrajectoryModeSliceFieldRef({
      sourceId: pinnedSource.id,
      path: effectivePath,
      cacheKey: activeCacheKey,
      modeSlice2D: modeSlice,
      ...(modeVolume3D ? { modeVolume3D } : {}),
      payloadLeaseId: leaseId,
      modeIndex: peakIndex,
      representation: existingRef?.representation ?? "amplitude",
      showNodes: existingRef?.showNodes ?? true,
      showArrows: existingRef?.showArrows ?? false,
      plane: existingRef?.plane ?? "xy",
      sliceFraction: existingRef?.sliceFraction ?? 0.5,
    });

    store.setActiveResultFieldRef(fieldRef);
    store.patchFocus({
      frequencyHz: peak.frequency_hz,
      pointIndex: peakIndex,
    });
    if (options?.ensureSpatialPane !== false && store.get().splitMode === "solo") {
      store.setSplitMode("split-2d");
    }

    this.commit({
      ...this.state,
      selectedPeakIndex: peakIndex,
      spec: {
        ...this.state.spec,
        focus_frequency_hz: peak.frequency_hz,
      },
    });

    return fieldRef;
  }

  /**
   * Extract and visualize the 2D/3D spatial mode at ANY arbitrary frequency `frequencyHz`
   * (e.g. typed into Inspector or clicked on the PSD spectrum).
   */
  async extractModeAtFrequency(
    frequencyHz: number,
    options?: {
      readonly signal?: AbortSignal;
      readonly extract3D?: boolean;
      readonly fromSpectrum?: boolean;
      readonly ensureSpatialPane?: boolean;
    },
  ): Promise<ActiveResultFieldRef | null> {
    if (!Number.isFinite(frequencyHz) || frequencyHz < 0) {
      return null;
    }
    const spectrumSpec = options?.fromSpectrum ? this.state.lastSingleSpec : null;
    if (options?.fromSpectrum && (!spectrumSpec || spectrumSpec.path !== this.state.spec.path ||
        spectrumSpec.array_name !== this.state.spec.array_name)) return null;
    const sourceSpec = spectrumSpec ?? this.state.spec;
    const effectivePath = sourceSpec.path || this.state.selectedTrajectoryPath || "";
    if (!effectivePath) return null;
    if (spectrumSpec ? this.state.lastSingleResult?.fem_nodal : this.state.inspectMeta?.axis_order === "fem_nodal") {
      return this.openFemMode({ ...sourceSpec, path: effectivePath }, frequencyHz, options ?? {});
    }
    const store = this.getContextStore();
    const pinnedSource = buildEffectiveSourceForSingle(store.get().activeSource, effectivePath);
    const modeSpec: TrajectoryPipelineSpec = {
      ...sourceSpec,
      path: effectivePath,
      operation: "temporal_fft",
      focus_frequency_hz: frequencyHz,
      focus_frequencies_hz: [],
      extract_mode_3d: options?.extract3D ?? sourceSpec.extract_mode_3d ?? false,
    };
    try {
      const res = await this.getClient().runTrajectoryPipeline(modeSpec, {
        signal: options?.signal,
      });
      if (res.synthetic_fallback === true || !res.mode_slice_2d) {
        return null;
      }
      const modeVol = res.mode_volumes_3d?.[0];
      const leaseId = `lease:${res.cache_key}:mode:${Math.round(frequencyHz)}`;
      this.getDerivedRegistry().putPayload(leaseId, modeVol ?? res.mode_slice_2d);
      const existingRef = store.get().activeResultFieldRef;
      const fieldRef = buildTrajectoryModeSliceFieldRef({
        sourceId: pinnedSource.id,
        path: effectivePath,
        cacheKey: res.cache_key,
        modeSlice2D: res.mode_slice_2d,
        ...(modeVol ? { modeVolume3D: modeVol } : {}),
        payloadLeaseId: leaseId,
        representation: existingRef?.representation ?? "amplitude",
        showNodes: existingRef?.showNodes ?? true,
        showArrows: existingRef?.showArrows ?? Boolean(modeVol),
        plane: existingRef?.plane ?? "xy",
        sliceFraction: existingRef?.sliceFraction ?? 0.5,
      });
      store.setActiveResultFieldRef(fieldRef);
      store.patchFocus({ frequencyHz });
      if (options?.ensureSpatialPane !== false && store.get().splitMode === "solo") {
        store.setSplitMode(modeVol && modeVol.nz > 1 ? "split-3d" : "split-2d");
      }
      this.commit({
        ...this.state,
        spec: {
          ...this.state.spec,
          focus_frequency_hz: frequencyHz,
        },
      });
      return fieldRef;
    } catch (error) {
      this.commit({
        ...this.state,
        runSingleError: errorMessage(error),
      });
      return null;
    }
  }

  applyQuickSpeedPreset(preset: "full" | "draft_50" | "stride_2"): void {
    const grid = this.state.inspectMeta?.grid_shape;
    const nx = grid?.[0] ?? 200;
    const ny = grid?.[1] ?? 200;
    const nz = grid?.[2] ?? 1;
    if (preset === "full") {
      this.updateSpec({
        strides: null,
        downsample_shape: null,
      });
      return;
    }
    if (preset === "draft_50") {
      this.updateSpec({
        strides: null,
        downsample_shape: [Math.max(1, nz), Math.min(50, ny), Math.min(50, nx)],
      });
      return;
    }
    this.updateSpec({
      strides: [1, 1, ny > 1 ? 2 : 1, nx > 1 ? 2 : 1],
      downsample_shape: null,
    });
  }

  async refreshDeviceInfo(signal?: AbortSignal): Promise<PostprocessDeviceInfo | null> {
    const client = this.getClient();
    if (!client.fetchPostprocessDeviceInfo) return this.state.deviceInfo;
    try {
      const info = await client.fetchPostprocessDeviceInfo({ signal });
      this.commit({
        ...this.state,
        deviceInfo: info,
      });
      return info;
    } catch {
      return this.state.deviceInfo;
    }
  }

  getSinglePythonScript(): string {
    return generateTrajectoryPythonScript(
      this.state.spec,
      this.state.inspectMeta ?? undefined,
    );
  }

  setFolderScanPathInput(path: string): void {
    this.commit({ ...this.state, folderScanPathInput: path });
  }

  setFolderScanRecursive(recursive: boolean): void {
    this.commit({ ...this.state, folderScanRecursive: recursive });
  }

  async scanFolder(
    folderPath?: string,
    options?: { readonly recursive?: boolean; readonly glob?: string | null; readonly signal?: AbortSignal },
  ): Promise<FolderBatchAnalysisSource | null> {
    const targetPath = (folderPath ?? this.state.folderScanPathInput).trim();
    if (!targetPath) {
      this.commit({
        ...this.state,
        folderScanError: "Enter a canonical folder path to scan trajectories.",
      });
      return null;
    }
    this.activeFolderScanAbortController?.abort("Superseded by newer folder scan");
    const { controller, cleanup } = createLinkedAbortController(options?.signal);
    this.activeFolderScanAbortController = controller;
    const scanRev = ++this.folderScanRevision;
    const ownerToken = this.captureOwnerToken();
    const pinnedClient = this.getClient();

    const recursive = options?.recursive ?? this.state.folderScanRecursive;
    this.commit({
      ...this.state,
      folderScanPathInput: targetPath,
      folderScanRecursive: recursive,
      folderScanning: true,
      folderScanError: null,
    });

    try {
      const scan = await pinnedClient.scanTrajectoryFolder(
        {
          folder_path: targetPath,
          recursive,
          ...(options?.glob ? { glob: options.glob } : {}),
        },
        { signal: controller.signal },
      );

      if (
        !this.isOwnerCurrent(ownerToken) ||
        this.folderScanRevision !== scanRev ||
        controller.signal.aborted
      ) {
        return null;
      }

      const memberPaths = scan.members.map((m) => m.path);
      const paramName = scan.detected_sweep?.name ?? "index";
      const paramUnit = scan.detected_sweep?.unit ?? "";
      const paramValues: Array<number | string> = scan.members.map((m, idx) => {
        if (m.sweep_value != null && Number.isFinite(m.sweep_value)) {
          return m.sweep_value;
        }
        if (scan.detected_sweep?.values[idx] != null) {
          return scan.detected_sweep.values[idx]!;
        }
        return idx;
      });

      const batchSource: FolderBatchAnalysisSource = {
        kind: "folder-batch",
        id: `folder-batch:${scan.root_path}`,
        rootPath: scan.root_path,
        label: basenameOfPath(scan.root_path) || scan.root_path,
        memberPaths,
        sweepParameter: {
          name: paramName,
          unit: paramUnit,
          values: paramValues,
        },
        discoveryRevision: Date.now(),
      };

      const store = this.getContextStore();
      store.setActiveSource(batchSource, { preserveFocus: true });

      const firstPath = memberPaths[0] ?? this.state.selectedTrajectoryPath;
      this.commit({
        ...this.state,
        folderScanning: false,
        folderScanError: null,
        folderScanResult: scan,
        folderScanPathInput: scan.root_path,
        batchSweepParamName: paramName,
        batchSweepParamUnit: paramUnit,
        batchMemberValues: paramValues.map((v) => String(v)),
        selectedTrajectoryPath: firstPath,
        spec: firstPath ? { ...this.state.spec, path: firstPath } : this.state.spec,
      });

      if (firstPath) {
        await this.inspectTrajectoryPath(firstPath, undefined, controller.signal);
      }
      if (this.isOwnerCurrent(ownerToken) && !controller.signal.aborted) {
        void this.loadSavedRecipes(batchSource, controller.signal);
      }
      return batchSource;
    } catch (error) {
      if (
        this.isOwnerCurrent(ownerToken) &&
        this.folderScanRevision === scanRev &&
        !controller.signal.aborted
      ) {
        this.commit({
          ...this.state,
          folderScanning: false,
          folderScanError: errorMessage(error),
        });
      }
      return null;
    } finally {
      cleanup();
      if (this.activeFolderScanAbortController === controller) {
        this.activeFolderScanAbortController = null;
      }
    }
  }

  setBatchAggregationMode(mode: FolderBatchAggregationMode): void {
    if (this.state.batchAggregationMode === mode) return;
    this.commit({ ...this.state, batchAggregationMode: mode });
  }

  setBatchConcurrency(concurrency: number): void {
    const clamped = Math.max(1, Math.min(8, Math.floor(concurrency)));
    this.commit({ ...this.state, batchConcurrency: clamped });
  }

  updateBatchSweepParameter(patch: {
    readonly name?: string;
    readonly unit?: string;
  }): void {
    const nextName = patch.name ?? this.state.batchSweepParamName;
    const nextUnit = patch.unit ?? this.state.batchSweepParamUnit;
    this.commit({
      ...this.state,
      batchSweepParamName: nextName,
      batchSweepParamUnit: nextUnit,
    });
    this.syncEditedSweepBackToSource(nextName, nextUnit, this.state.batchMemberValues);
  }

  updateBatchMemberValue(index: number, rawValue: string): void {
    const next = [...this.state.batchMemberValues];
    while (next.length <= index) next.push("");
    next[index] = rawValue;
    this.commit({
      ...this.state,
      batchMemberValues: next,
    });
    this.syncEditedSweepBackToSource(
      this.state.batchSweepParamName,
      this.state.batchSweepParamUnit,
      next,
    );
  }

  private syncEditedSweepBackToSource(
    name: string,
    unit: string,
    rawValues: readonly string[],
  ): void {
    const store = this.getContextStore();
    const active = store.get().activeSource;
    if (active?.kind !== "folder-batch") return;
    const parsedValues = active.memberPaths.map((_, idx) =>
      parseSweepValueInput(rawValues[idx] ?? String(idx)),
    );
    store.setActiveSource(
      {
        ...active,
        sweepParameter: {
          name: name.trim() || "index",
          unit: unit.trim(),
          values: parsedValues,
        },
      },
      { preserveDerived: true, preserveField: true, preserveFocus: true },
    );
  }

  private resolveEffectiveFolderBatchSource(
    explicitSource?: FolderBatchAnalysisSource | null,
  ): FolderBatchAnalysisSource | null {
    const storeSource = this.getContextStore().get().activeSource;
    const base =
      explicitSource ??
      (storeSource?.kind === "folder-batch" ? storeSource : null);
    if (!base) return null;
    const values = base.memberPaths.map((_, idx) => {
      const raw = this.state.batchMemberValues[idx];
      if (raw !== undefined && raw.trim().length > 0) {
        return parseSweepValueInput(raw);
      }
      return base.sweepParameter?.values[idx] ?? idx;
    });
    return {
      ...base,
      sweepParameter: {
        name: this.state.batchSweepParamName.trim() || base.sweepParameter?.name || "index",
        unit: this.state.batchSweepParamUnit.trim(),
        values,
      },
    };
  }

  getFolderBatchPythonScript(
    explicitSource?: FolderBatchAnalysisSource | null,
  ): string {
    const source = this.resolveEffectiveFolderBatchSource(explicitSource);
    const fallbackSource: FolderBatchAnalysisSource = source ?? {
      kind: "folder-batch",
      id: "folder-batch:preview",
      rootPath: this.state.folderScanPathInput || "/path/to/sweep",
      label: "Folder Batch",
      memberPaths: this.state.selectedTrajectoryPath ? [this.state.selectedTrajectoryPath] : [],
      sweepParameter: {
        name: this.state.batchSweepParamName,
        unit: this.state.batchSweepParamUnit,
        values: this.state.batchMemberValues.map(parseSweepValueInput),
      },
      discoveryRevision: 1,
    };
    const recipeSpec: FolderBatchRecipeSpec = {
      ...this.state.spec,
      roi_box: normalizeRoiBox(this.state.spec.roi_box),
    };
    return generateFolderBatchPythonScript(
      fallbackSource,
      recipeSpec,
      this.state.batchAggregationMode,
    );
  }

  async runBatchRecipe(options?: {
    readonly source?: FolderBatchAnalysisSource;
    readonly aggregationMode?: FolderBatchAggregationMode;
    readonly concurrency?: number;
    readonly specOverride?: Partial<FolderBatchRecipeSpec>;
    readonly signal?: AbortSignal;
  }): Promise<FolderBatchRunResult | null> {
    const effectiveSource = this.resolveEffectiveFolderBatchSource(options?.source);
    if (!effectiveSource || effectiveSource.memberPaths.length === 0) {
      this.commit({
        ...this.state,
        batchError: "Open or scan a folder with at least one trajectory before running batch.",
      });
      return null;
    }

    this.cancelBatchRecipe();
    const revision = ++this.batchRevision;
    const ownerToken = this.captureOwnerToken();
    const pinnedClient = this.getClient();
    const abortController = new AbortController();
    this.activeBatchAbortController = abortController;

    const externalSignal = options?.signal;
    const onExternalAbort = () => abortController.abort(externalSignal?.reason);
    if (externalSignal) {
      if (externalSignal.aborted) {
        abortController.abort(externalSignal.reason);
      } else {
        externalSignal.addEventListener("abort", onExternalAbort, { once: true });
      }
    }

    const aggregationMode = options?.aggregationMode ?? this.state.batchAggregationMode;
    const concurrency = options?.concurrency ?? this.state.batchConcurrency;
    const batchSpec: FolderBatchRecipeSpec = {
      ...this.state.spec,
      ...(options?.specOverride ?? {}),
      roi_box: normalizeRoiBox(
        options?.specOverride?.roi_box !== undefined
          ? options.specOverride.roi_box
          : this.state.spec.roi_box,
      ),
    };

    this.commit({
      ...this.state,
      batchAggregationMode: aggregationMode,
      batchRunning: true,
      batchError: null,
      batchProgress: {
        total: effectiveSource.memberPaths.length,
        completed: 0,
        failed: 0,
        cachedHits: 0,
        activePaths: [],
        cancelled: false,
      },
    });

    try {
      const persistence = this.getPersistenceAdapter(effectiveSource, pinnedClient);
      const batchDerivedOwnerKey =
        this.getDerivedDatasetOwnerKey() ??
        (ownerToken.workspaceOwnerKey !== "default" ? ownerToken.workspaceOwnerKey : undefined);
      const outcome = await runFolderBatchRecipe(effectiveSource, batchSpec, {
        aggregationMode,
        concurrency,
        signal: abortController.signal,
        client: pinnedClient,
        registry: this.getDerivedRegistry(),
        ...(batchDerivedOwnerKey ? { ownerKey: batchDerivedOwnerKey } : {}),
        persistence,
        sweepParamName: effectiveSource.sweepParameter?.name,
        sweepParamUnit: effectiveSource.sweepParameter?.unit,
        shouldCommitResult: () =>
          this.isOwnerCurrent(ownerToken) && this.batchRevision === revision,
        onProgress: (progress) => {
          if (!this.isOwnerCurrent(ownerToken) || this.batchRevision !== revision) return;
          this.commit({
            ...this.state,
            batchProgress: progress,
          });
        },
      });

      if (
        outcome.committed === false ||
        !this.isOwnerCurrent(ownerToken) ||
        this.batchRevision !== revision
      ) {
        return null;
      }

      const store = this.getContextStore();
      const currentActive = store.get().activeSource;
      const batchStillCurrent =
        !currentActive || currentActive.id === effectiveSource.id;
      if (
        batchStillCurrent &&
        outcome.completedRows.length > 0 &&
        outcome.derivedDataset.isSynthetic !== true
      ) {
        store.setActiveDerivedDatasetId(outcome.derivedDataset.id);
        store.patchFocus({
          datasetId: outcome.derivedDataset.id,
          roiBox: batchSpec.roi_box ?? null,
        });
      }

      this.commit({
        ...this.state,
        batchRunning: false,
        batchError: null,
        lastBatchResult: outcome,
        batchProgress: {
          total: outcome.total,
          completed: outcome.completedRows.length,
          failed: outcome.failures.length,
          cachedHits: outcome.cachedHits,
          activePaths: [],
          cancelled: outcome.cancelled,
        },
      });

      if (!outcome.cancelled && batchSpec.persist_to_results) {
        void this.loadSavedRecipes(effectiveSource);
      }

      return outcome;
    } catch (error) {
      if (this.isOwnerCurrent(ownerToken) && this.batchRevision === revision) {
        this.commit({
          ...this.state,
          batchRunning: false,
          batchError: errorMessage(error),
        });
      }
      return null;
    } finally {
      if (externalSignal) {
        externalSignal.removeEventListener("abort", onExternalAbort);
      }
      if (this.activeBatchAbortController === abortController) {
        this.activeBatchAbortController = null;
      }
    }
  }

  cancelBatchRecipe(): void {
    if (this.activeBatchAbortController) {
      this.activeBatchAbortController.abort("Cancelled by user");
      this.activeBatchAbortController = null;
      if (this.state.batchRunning) {
        this.commit({
          ...this.state,
          batchRunning: false,
          batchProgress: this.state.batchProgress
            ? { ...this.state.batchProgress, cancelled: true, activePaths: [] }
            : null,
        });
      }
    }
  }

  async openInTargetModule(
    moduleId: "analysis.dispersion" | "analysis.resonance" | "analysis.eigensolve",
    options?: {
      readonly derivedDatasetId?: string | null;
      readonly useBatchResult?: boolean;
      readonly openAnalyzeDeps?: OpenAnalyzeForSourceDeps;
    },
  ): Promise<OpenAnalyzeForSourceOutcome | null> {
    const store = this.getContextStore();
    const activeSource = store.get().activeSource;
    const effectivePath =
      this.state.spec.path || this.state.selectedTrajectoryPath || "";
    const source =
      activeSource ?? (effectivePath ? buildEffectiveSourceForSingle(null, effectivePath) : null);
    if (!source) return null;

    const derivedDatasetId =
      options?.derivedDatasetId ??
      (options?.useBatchResult
        ? this.state.lastBatchResult?.derivedDataset.id
        : this.state.lastSingleDerivedDatasetId ??
          this.state.lastBatchResult?.derivedDataset.id) ??
      undefined;

    const input: OpenAnalyzeForSourceInput = {
      source,
      moduleId,
      ...(derivedDatasetId ? { derivedDatasetId } : {}),
      focus: {
        ...(derivedDatasetId ? { datasetId: derivedDatasetId } : {}),
        ...(this.state.spec.focus_frequency_hz != null
          ? { frequencyHz: this.state.spec.focus_frequency_hz }
          : {}),
        roiBox: normalizeRoiBox(this.state.spec.roi_box),
      },
    };

    if (this.deps.openAnalyze) {
      return this.deps.openAnalyze(input);
    }
    return openAnalyzeForSource(input, {
      analysisContext: store,
      derivedRegistry: this.getDerivedRegistry(),
      ...(this.runtimeApi ? { api: this.runtimeApi } : {}),
      ...this.deps.openAnalyzeDeps,
      ...options?.openAnalyzeDeps,
    });
  }

  private async saveRecipeInternal(
    source: AnalysisSource,
    input: {
      readonly recordId: string;
      readonly label: string;
      readonly schemaVersion: string;
      readonly payload: Readonly<Record<string, unknown>>;
    },
    options?: {
      readonly ownerToken?: PostprocessWorkspaceOwnerToken;
      readonly adapter?: AnalysisPersistenceAdapter;
      readonly commitToState?: boolean;
    },
  ): Promise<SavedAnalysisRecord | null> {
    const ownerToken = options?.ownerToken ?? this.captureOwnerToken();
    if (!this.isOwnerCurrent(ownerToken)) {
      return null;
    }
    try {
      const adapter = options?.adapter ?? this.getPersistenceAdapter(source);
      const saved = await adapter.saveRecord(source, {
        recordId: input.recordId,
        kind: "postprocess-recipe",
        sourceId: source.id,
        moduleId: POSTPROCESS_MODULE_ID,
        label: input.label,
        schemaVersion: input.schemaVersion,
        payload: input.payload,
        updatedAtIso: new Date().toISOString(),
      });
      if (!this.isOwnerCurrent(ownerToken)) {
        return null;
      }
      if (options?.commitToState !== false) {
        const existing = this.state.savedRecipes.filter(
          (r) => r.recordId !== saved.recordId,
        );
        this.commit({
          ...this.state,
          savedRecipes: [saved, ...existing],
        });
      }
      return saved;
    } catch {
      return null;
    }
  }

  async saveCurrentRecipe(options?: {
    readonly label?: string;
    readonly mode?: "single-trajectory" | "folder-batch";
  }): Promise<SavedAnalysisRecord | null> {
    const store = this.getContextStore();
    const activeSource = store.get().activeSource;
    const effectivePath = this.state.spec.path || this.state.selectedTrajectoryPath || "";
    const source =
      activeSource ?? (effectivePath ? buildEffectiveSourceForSingle(null, effectivePath) : null);
    if (!source) {
      this.commit({
        ...this.state,
        recipeStatusMessage: "Open a trajectory or folder before saving a recipe.",
      });
      return null;
    }

    const ownerToken = this.captureOwnerToken();
    const pinnedAdapter = this.getPersistenceAdapter(source, this.getClient());
    const mode =
      options?.mode ??
      (source.kind === "folder-batch" ? "folder-batch" : "single-trajectory");
    const label =
      options?.label?.trim() ||
      (mode === "folder-batch"
        ? `${source.label} · ${this.state.batchAggregationMode} (${this.state.spec.operation})`
        : `${basenameOfPath(effectivePath || source.label)} · ${this.state.spec.operation}`);

    this.commit({ ...this.state, savingRecipe: true, recipeStatusMessage: null });

    try {
      const record: SavedAnalysisRecord = {
        recordId: `recipe:${mode}:${Date.now()}`,
        kind: "postprocess-recipe",
        sourceId: source.id,
        moduleId: POSTPROCESS_MODULE_ID,
        label,
        schemaVersion:
          mode === "folder-batch"
            ? "analysis.postprocess.folder_batch.v1"
            : "analysis.postprocess.single.v1",
        payload: {
          kind: mode,
          spec: { ...this.state.spec, roi_box: normalizeRoiBox(this.state.spec.roi_box) },
          ...(mode === "folder-batch"
            ? {
                aggregationMode: this.state.batchAggregationMode,
                sweepParamName: this.state.batchSweepParamName,
                sweepParamUnit: this.state.batchSweepParamUnit,
              }
            : {}),
        },
        updatedAtIso: new Date().toISOString(),
      };
      const saved = await pinnedAdapter.saveRecord(source, record);
      if (!this.isOwnerCurrent(ownerToken)) {
        return null;
      }
      const nextList = [
        saved,
        ...this.state.savedRecipes.filter((item) => item.recordId !== saved.recordId),
      ];
      this.commit({
        ...this.state,
        savingRecipe: false,
        savedRecipes: nextList,
        recipeStatusMessage: `Saved recipe "${saved.label}" (${pinnedAdapter.scope}).`,
      });
      return saved;
    } catch (error) {
      if (this.isOwnerCurrent(ownerToken)) {
        this.commit({
          ...this.state,
          savingRecipe: false,
          recipeStatusMessage: `Failed to save recipe: ${errorMessage(error)}`,
        });
      }
      return null;
    }
  }

  async loadSavedRecipes(
    explicitSource?: AnalysisSource | null,
    signal?: AbortSignal,
  ): Promise<readonly SavedAnalysisRecord[]> {
    const source = explicitSource ?? this.getContextStore().get().activeSource;
    if (!source) {
      this.commit({ ...this.state, savedRecipes: [] });
      return [];
    }

    this.activeRecipeAbortController?.abort("Superseded by newer saved recipe load");
    const { controller, cleanup } = createLinkedAbortController(signal);
    this.activeRecipeAbortController = controller;
    const recipeRev = ++this.recipeRevision;
    const ownerToken = this.captureOwnerToken();
    const pinnedAdapter = this.getPersistenceAdapter(source, this.getClient());

    try {
      const all = await pinnedAdapter.listRecords(source, controller.signal);
      if (
        !this.isOwnerCurrent(ownerToken) ||
        this.recipeRevision !== recipeRev ||
        controller.signal.aborted
      ) {
        return [];
      }
      const recipes = all.filter((r) => r.kind === "postprocess-recipe");
      this.commit({ ...this.state, savedRecipes: recipes });
      return recipes;
    } catch {
      if (
        !this.isOwnerCurrent(ownerToken) ||
        this.recipeRevision !== recipeRev ||
        controller.signal.aborted
      ) {
        return [];
      }
      return this.state.savedRecipes;
    } finally {
      cleanup();
      if (this.activeRecipeAbortController === controller) {
        this.activeRecipeAbortController = null;
      }
    }
  }

  async deleteSavedRecipe(recordId: string): Promise<void> {
    const source = this.getContextStore().get().activeSource;
    if (!source) return;
    const ownerToken = this.captureOwnerToken();
    const pinnedAdapter = this.getPersistenceAdapter(source, this.getClient());
    try {
      await pinnedAdapter.deleteRecord(source, recordId);
      if (!this.isOwnerCurrent(ownerToken)) return;
      this.commit({
        ...this.state,
        savedRecipes: this.state.savedRecipes.filter((r) => r.recordId !== recordId),
        recipeStatusMessage: "Removed saved recipe.",
      });
    } catch (error) {
      if (!this.isOwnerCurrent(ownerToken)) return;
      this.commit({
        ...this.state,
        recipeStatusMessage: `Delete failed: ${errorMessage(error)}`,
      });
    }
  }

  applySavedRecipe(record: SavedAnalysisRecord): void {
    const payload = record.payload as {
      readonly spec?: Partial<TrajectoryPipelineSpec>;
      readonly aggregationMode?: FolderBatchAggregationMode;
      readonly sweepParamName?: string;
      readonly sweepParamUnit?: string;
    };
    if (payload.spec) {
      this.updateSpec(payload.spec);
    }
    if (payload.aggregationMode) {
      this.setBatchAggregationMode(payload.aggregationMode);
    }
    if (payload.sweepParamName !== undefined || payload.sweepParamUnit !== undefined) {
      this.updateBatchSweepParameter({
        ...(payload.sweepParamName !== undefined ? { name: payload.sweepParamName } : {}),
        ...(payload.sweepParamUnit !== undefined ? { unit: payload.sweepParamUnit } : {}),
      });
    }
    this.commit({
      ...this.state,
      recipeStatusMessage: `Applied recipe "${record.label}".`,
    });
  }

  setCopyStatusMessage(message: string | null): void {
    this.commit({ ...this.state, copyStatusMessage: message });
  }
}

export function createPostprocessWorkspaceController(
  deps?: PostprocessWorkspaceDeps,
  initialPatch?: Partial<PostprocessWorkspaceState>,
): PostprocessWorkspaceController {
  return new PostprocessWorkspaceController(deps, initialPatch);
}

export const postprocessWorkspaceController = new PostprocessWorkspaceController();

const controllersByAnalysisContext = new WeakMap<
  AnalysisContextStore,
  PostprocessWorkspaceController
>();

/**
 * Returns the dedicated `PostprocessWorkspaceController` scoped to a kernel's
 * `AnalysisContextStore` (falling back to the default singleton only outside a kernel
 * or when bound to the module-default `analysisContextStore`).
 */
export function getPostprocessWorkspaceControllerForContext(
  contextStore?: AnalysisContextStore | null,
  derivedRegistry?: DerivedDatasetRegistry | null,
): PostprocessWorkspaceController {
  if (!contextStore || contextStore === analysisContextStore) {
    return postprocessWorkspaceController;
  }
  const existing = controllersByAnalysisContext.get(contextStore);
  if (existing) {
    if (derivedRegistry) {
      existing.setDerivedRegistry(derivedRegistry);
    }
    return existing;
  }
  const created = new PostprocessWorkspaceController({
    analysisContext: contextStore,
    ...(derivedRegistry ? { derivedRegistry } : {}),
  });
  controllersByAnalysisContext.set(contextStore, created);
  return created;
}

export function usePostprocessWorkspaceController(
  explicitController?: PostprocessWorkspaceController,
): PostprocessWorkspaceController {
  const kernel = useContext(KernelContext);
  return (
    explicitController ??
    getPostprocessWorkspaceControllerForContext(
      kernel?.analysisContext,
      kernel?.derivedDatasets,
    )
  );
}

export function usePostprocessWorkspaceSelector<T>(
  selector: (state: PostprocessWorkspaceState) => T,
  controller: PostprocessWorkspaceController = postprocessWorkspaceController,
): T {
  const selectedRef = useRef<{ selected: T } | null>(null);

  const subscribe = useCallback(
    (listener: () => void) => controller.subscribe(listener),
    [controller],
  );

  const getSelectedSnapshot = useCallback(() => {
    const selected = selector(controller.get());
    const previous = selectedRef.current;
    if (previous && Object.is(previous.selected, selected)) {
      return previous.selected;
    }
    selectedRef.current = { selected };
    return selected;
  }, [controller, selector]);

  return useSyncExternalStore(
    subscribe,
    getSelectedSnapshot,
    getSelectedSnapshot,
  );
}
