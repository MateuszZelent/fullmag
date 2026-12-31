import { studyResultCacheKey } from "@/kernel/api/studyResultPlayback";
import type {
  CommandContext,
  CommandContribution,
  CommandResult,
} from "@/kernel/commands/commandTypes";
import type { LayoutController } from "@/kernel/layout/LayoutController";
import { analyzeShellState } from "@/kernel/layout/analyzeShellState";

import {
  createTrajectoryPostprocessingClient,
  type ControlRoomApiTargetLike,
  type TrajectoryInspectRequest,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { resolveSignalRecording } from "@/shared/domain/analysis/signalRecording";
import { isSignalAnalysis } from "@/shared/domain/analysis/signalSettings";
import {
  createDefaultTargetScopeFromCatalog,
  resolveInspectedTargetCatalog,
  type TrajectoryInspectWithTarget,
} from "@/shared/domain/analysis/targetScopeModel";

import {
  ANALYZE_NODE_INSPECTOR_TOOL_ID,
  analysisContextStore,
  buildActiveStudySourceId,
  extractActiveStudySourceIdentity,
  type AnalysisContextStore,
} from "./analysisContextStore";
import { resolveFolderPathForSource } from "./analysisPersistenceAdapter";
import type {
  ActiveResultFieldRef,
  AnalysisDatasetDescriptor,
  AnalysisSource,
  AnalysisSourceCapabilities,
  AnalyzeModuleId,
  AnalyzeSpatialQuantityOption,
  AnalyzeSplitMode,
  AnalyzeViewSurface,
  OpenAnalyzeForSourceInput,
} from "./analysisContextTypes";
import {
  ANALYZE_MODULE_REGISTRY,
  type AnalyzeModuleRegistry,
} from "./analyzeModuleRegistry";
import {
  createAnalysisSourceAdapterRegistry,
  deriveCapabilitiesFromDatasets,
  getAnalysisSourceAdapterRegistryForApi,
  type AnalysisSourceAdapterRegistry,
} from "./analysisSourceAdapters";
import type { DerivedDatasetRegistry } from "./derivedDatasetRegistry";
import {
  findStarterTemplate,
  type AnalyzeStarterTemplate,
} from "./workspace/analyzeTemplates";
import {
  loadAnalyzeWorkspaceFromSidecar,
  saveAnalyzeWorkspaceToScene,
  saveAnalyzeWorkspaceToSidecar,
  type AnalyzeSceneDefinitionsApiLike,
  type AnalyzeSidecarApiLike,
} from "./workspace/analyzeWorkspacePersistence";
import {
  analyzeWorkspaceStore,
  type AnalyzeWorkspaceStore,
  type SourceInspectionRecord,
} from "./workspace/analyzeWorkspaceStore";
import type {
  AnalysisInputBinding,
  AnalysisInstance,
  AnalysisTargetScope,
  AnalysisViewNode,
} from "./workspace/analyzeWorkspaceTypes";

/** Legacy combined command ID (routed cleanly to the 5 Spec 36 §3 intents). */
export const OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID = "analyze.openForSource";

/** Canonical 5 opening intent command IDs (Spec 36 §3). Zero auto-compute! */
export const ANALYZE_OPEN_SOURCE_COMMAND_ID = "analyze.openSource";
export const ANALYZE_CREATE_DRAFT_INSTANCE_COMMAND_ID = "analyze.createDraftInstance";
export const ANALYZE_OPEN_SAVED_ANALYSIS_COMMAND_ID = "analyze.openSavedAnalysis";
export const ANALYZE_OPEN_RESULT_COMMAND_ID = "analyze.openResult";
export const ANALYZE_INSTANTIATE_TEMPLATE_COMMAND_ID = "analyze.instantiateTemplate";
export const ANALYZE_SAVE_WORKSPACE_COMMAND_ID = "analyze.saveWorkspace";

export const ANALYZE_VIEWPORT_MODULE_ID = "analysis-plots";

export interface StageAnalyzeTarget {
  readonly moduleId: AnalyzeModuleId;
  readonly rightToolId?: string;
  readonly viewSurface?: AnalyzeViewSurface;
  readonly splitMode?: AnalyzeSplitMode;
}

function readLowerString(
  config: Readonly<Record<string, unknown>> | null | undefined,
  keys: readonly string[],
): string {
  if (!config) return "";
  for (const key of keys) {
    const val = config[key];
    if (typeof val === "string" && val.trim().length > 0) {
      return val.trim().toLowerCase();
    }
  }
  return "";
}

function hasMultiKConfig(
  config: Readonly<Record<string, unknown>> | null | undefined,
): boolean {
  if (!config) return false;
  if (config.finite_k === true) return true;
  const kSampling = config.k_sampling;
  if (kSampling && typeof kSampling === "object") {
    const kind = readLowerString(kSampling as Record<string, unknown>, [
      "kind",
      "mode",
      "type",
    ]);
    if (
      kind.includes("path") ||
      kind.includes("grid") ||
      kind.includes("dispersion") ||
      kind.includes("finite_k")
    ) {
      return true;
    }
  }
  return false;
}

/**
 * Canonical 1:1 mapping from Study stage kind & config to the suggested Analyze
 * module ID for explicit `"Open in Analyze -> <Module>"` or `"Open result"` links.
 */
export function resolveStageAnalyzeTarget(
  stageKind: string,
  stageConfig?: Readonly<Record<string, unknown>> | null,
): StageAnalyzeTarget {
  const normalizedKind = stageKind.trim().toLowerCase();
  const modeHint = readLowerString(stageConfig, [
    "calculation_mode",
    "response_kind",
    "k_mode",
    "mode",
    "sweep_kind",
    "sweep",
    "product_kind",
  ]);

  switch (normalizedKind) {
    case "eigenmodes":
    case "eigensolve":
    case "eigen":
    case "modal_eigen": {
      if (
        modeHint === "field-sweep" ||
        modeHint === "field_sweep" ||
        modeHint === "field"
      ) {
        return { moduleId: "analysis.resonance" };
      }
      // Multi-k / modal dispersion Eigensolve preserves `analysis.eigensolve` identity
      // (exposing Modal Dispersion as a view of Eigensolve rather than generic Dispersion).
      return { moduleId: "analysis.eigensolve" };
    }

    case "frequency_response":
    case "driven_response": {
      if (
        modeHint === "response_map" ||
        modeHint.includes("dispersion") ||
        hasMultiKConfig(stageConfig)
      ) {
        return { moduleId: "analysis.dispersion" };
      }
      return { moduleId: "analysis.resonance" };
    }

    case "fft_response":
    case "dynamic_structure_factor": {
      if (
        modeHint === "finite_k" ||
        modeHint.includes("dispersion") ||
        modeHint.includes("dsf") ||
        hasMultiKConfig(stageConfig)
      ) {
        return { moduleId: "analysis.dispersion" };
      }
      return { moduleId: "analysis.resonance" };
    }

    case "hysteresis":
    case "hysteresis_loop":
    case "hysteresis_family":
      return { moduleId: "analysis.hysteresis" };

    case "run":
    case "relax":
    case "autosave":
    case "table_autosave":
    case "time_domain":
    case "llg":
    case "save_state":
      return { moduleId: "analysis.time-traces" };

    case "antenna_field_solve":
    case "antenna":
      return { moduleId: "analysis.resonance", rightToolId: "antenna" };

    default:
      return { moduleId: "analysis.runs" };
  }
}

/**
 * Legacy helper retained for compatibility with catalog suggestions & tests.
 * Note: `analyze.openSource` NEVER auto-selects a computation method from this helper!
 */
export function resolveDefaultModuleForSource(
  source: AnalysisSource,
  capabilities?: AnalysisSourceCapabilities | null,
): AnalyzeModuleId {
  if (source.kind === "standalone-file") {
    return "analysis.fft-spectrum";
  }

  const datasets = capabilities?.availableDatasets ?? [];
  const has = (kind: AnalysisSourceCapabilities["availableDatasets"][number]) =>
    datasets.includes(kind);

  if (source.kind === "folder-batch") {
    if (has("folder_sweep_map")) return "analysis.resonance";
    return "analysis.sweep-map";
  }

  if (has("dispersion_2d_ifc") || has("dispersion_1d") || has("dsf_3d") || has("dsf_1d")) {
    return "analysis.dispersion";
  }
  if (has("fmr_field_map") || has("fmr_spectrum")) {
    return "analysis.resonance";
  }
  if (has("eigen_spectrum") || has("parametric_cube")) {
    return "analysis.eigensolve";
  }
  if (has("hysteresis_loop")) {
    return "analysis.hysteresis";
  }
  if (has("core_trajectory")) {
    return "analysis.core-tracking";
  }
  if (has("stft_spectrogram")) {
    return "analysis.stft";
  }
  if (has("time_trajectory")) {
    return "analysis.fft-spectrum";
  }

  return "analysis.runs";
}

export interface OpenAnalyzeForSourceLayoutLike {
  setActiveViewportMainModule(moduleId: string): void;
  setFocusedSlot?(slotId: Parameters<LayoutController["setFocusedSlot"]>[0]): void;
}

export interface OpenAnalyzeForSourceDeps {
  readonly api?: ControlRoomApiTargetLike;
  readonly analysisContext?: AnalysisContextStore;
  readonly analyzeWorkspace?: AnalyzeWorkspaceStore;
  readonly moduleRegistry?: AnalyzeModuleRegistry;
  readonly derivedRegistry?: DerivedDatasetRegistry;
  readonly adapterRegistry?: AnalysisSourceAdapterRegistry;
  readonly layout?: OpenAnalyzeForSourceLayoutLike;
  /** Optional read-only trajectory metadata inspector override (used by tests or custom clients). */
  readonly inspectTrajectory?: (
    request: TrajectoryInspectRequest,
    signal?: AbortSignal,
  ) => Promise<TrajectoryInspectWithTarget>;
  /** Optional sidecar client override for read-only hydrate / explicit save. */
  readonly sidecarApi?: AnalyzeSidecarApiLike;
  /** Optional guard evaluated directly before applying any resolved async open/inspection result. */
  readonly shouldApply?: () => boolean;
  readonly onOpened?: (result: {
    readonly source: AnalysisSource;
    readonly moduleId: AnalyzeModuleId;
    readonly instanceId?: string | null;
  }) => void;
}

export interface OpenAnalyzeForSourceOutcome {
  readonly source: AnalysisSource;
  readonly moduleId: AnalyzeModuleId;
  readonly instanceId?: string | null;
  /** True when the open was cancelled because owner/session/project changed before commit. */
  readonly cancelled?: boolean;
}

export interface OpenAnalyzeSourceInput {
  readonly source: AnalysisSource;
  readonly revision?: string | null;
  /** When `true`, skips async read-only metadata inspection (e.g. already inspected). */
  readonly skipInspection?: boolean;
  /** When `true`, skips read-only `.fullmag-analysis.json` sidecar hydration on open. */
  readonly skipSidecarHydrate?: boolean;
  /** When `true`, keeps the current Analyze left drawer & tree selection unchanged (for read-only inspection backfills). */
  readonly preserveDrawerView?: boolean;
  /** Inspect in the background without changing the open intent, selection, or save target. */
  readonly inspectionOnly?: boolean;
}

export interface OpenAnalyzeSourceOutcome {
  readonly source: AnalysisSource;
  readonly inspection?: SourceInspectionRecord | null;
  readonly hydratedFromSidecar?: boolean;
  readonly sidecarRevision?: number | null;
  readonly cancelled?: boolean;
}

export interface SaveAnalyzeWorkspaceOutcome {
  readonly ok: boolean;
  readonly scope?: "folder-sidecar" | "live-scene";
  readonly folderPath?: string | null;
  readonly revision?: number;
  readonly error?: string;
}

export interface CreateDraftInstanceIntentInput {
  readonly moduleId: AnalyzeModuleId;
  readonly source?: AnalysisSource | null;
  readonly sourceRevision?: string | null;
  readonly label?: string;
  readonly folderId?: string | null;
  readonly inputBindings?: readonly AnalysisInputBinding[];
  readonly targetScope?: AnalysisTargetScope;
  readonly draftParams?: Readonly<Record<string, unknown>>;
  readonly viewSurface?: AnalyzeViewSurface;
  readonly splitMode?: AnalyzeSplitMode;
  readonly rightToolId?: string;
}

export interface CreateDraftInstanceIntentOutcome {
  readonly instance: AnalysisInstance;
  readonly source: AnalysisSource | null;
}

export interface OpenSavedAnalysisIntentInput {
  readonly instanceId: string;
  readonly savedInstance?: AnalysisInstance;
  readonly source?: AnalysisSource | null;
  readonly viewId?: string | null;
  /** Explicit flag indicating the backing input source/file is missing on disk. */
  readonly missingInputReason?: string | null;
}

export interface OpenSavedAnalysisIntentOutcome {
  readonly instance: AnalysisInstance | null;
  readonly missingInput?: boolean;
  readonly missingInstance?: boolean;
}

export interface OpenAnalyzeResultIntentInput {
  readonly source: AnalysisSource;
  readonly resultId: string;
  readonly moduleId?: AnalyzeModuleId;
  readonly datasetId?: string;
  readonly datasetRevision?: string;
  readonly viewId?: string;
  readonly viewLabel?: string;
  readonly viewKind?: string;
  readonly outputKey?: string;
  readonly sampleId?: string;
  readonly itemId?: string;
  readonly branchId?: string;
  readonly fieldId?: string;
  readonly modeId?: string;
  readonly label?: string;
  readonly viewSurface?: AnalyzeViewSurface;
  readonly splitMode?: AnalyzeSplitMode;
  readonly rightToolId?: string;
  readonly focus?: OpenAnalyzeForSourceInput["focus"];
  readonly activeResultFieldRef?: ActiveResultFieldRef | null;
  readonly availableSpatialQuantities?: readonly AnalyzeSpatialQuantityOption[];
  readonly derivedDatasetId?: string | null;
  readonly parametricCubeDatasetId?: string | null;
  /** When `true`, reports an explicit missing-artifact diagnostic instead of opening stale/newer data. */
  readonly artifactMissing?: boolean;
  readonly missingArtifactReason?: string;
}

export interface OpenAnalyzeResultIntentOutcome {
  readonly instance: AnalysisInstance | null;
  readonly source: AnalysisSource;
  readonly missingArtifact?: boolean;
  readonly cancelled?: boolean;
}

export interface InstantiateTemplateIntentInput {
  readonly templateId?: string;
  readonly template?: AnalyzeStarterTemplate;
  readonly source?: AnalysisSource | null;
  readonly sourceRevision?: string | null;
  readonly folderLabel?: string;
  readonly parentFolderId?: string | null;
  readonly targetScope?: AnalysisTargetScope;
}

export interface InstantiateTemplateIntentOutcome {
  readonly ok: boolean;
  readonly folderId?: string;
  readonly instanceIds?: readonly string[];
  readonly warnings?: readonly string[];
  readonly error?: string;
}

const openSequenceByWorkspace = new WeakMap<AnalyzeWorkspaceStore, number>();
const openSequenceByContext = new WeakMap<AnalysisContextStore, number>();

function isValidAnalysisSource(value: unknown): value is AnalysisSource {
  if (!value || typeof value !== "object") return false;
  const rec = value as Record<string, unknown>;
  if (typeof rec.id !== "string" || rec.id.trim().length === 0) return false;
  return (
    rec.kind === "active-study" ||
    rec.kind === "saved-run" ||
    rec.kind === "folder-batch" ||
    rec.kind === "standalone-file"
  );
}

function parseOpenAnalyzeInput(input: unknown): OpenAnalyzeForSourceInput | null {
  if (!input || typeof input !== "object") return null;
  const candidate = input as Partial<OpenAnalyzeForSourceInput>;
  if (!isValidAnalysisSource(candidate.source)) return null;
  return candidate as OpenAnalyzeForSourceInput;
}

function normalizeActiveStudySourceForApi(
  source: AnalysisSource,
  api?: ControlRoomApiTargetLike,
): AnalysisSource {
  if (!api || source.kind !== "active-study") {
    return source;
  }
  const rawSession = source.sessionId.trim();
  const apiSession = api.getActiveSessionId?.()?.trim() ?? "";
  const effectiveSessionId =
    rawSession.length > 0 && rawSession !== "current"
      ? rawSession
      : apiSession.length > 0
        ? apiSession
        : rawSession || "current";
  const scopedId = buildActiveStudySourceId({
    apiBaseUrl: api.getBaseUrl?.(),
    sessionId: effectiveSessionId,
    sessionScopeKey: api.getSessionScopeKey?.() ?? null,
    runId: source.runId,
  });
  if (source.id === scopedId && source.sessionId === effectiveSessionId) {
    return source;
  }
  return {
    ...source,
    id: scopedId,
    sessionId: effectiveSessionId,
  };
}

function activateAnalyzeSurface(layout?: OpenAnalyzeForSourceLayoutLike): void {
  analyzeShellState.setLeftDrawerView("analyze-tree");
  if (layout) {
    layout.setActiveViewportMainModule(ANALYZE_VIEWPORT_MODULE_ID);
    layout.setFocusedSlot?.("viewport-main");
  }
}

function captureGuardSnapshot(
  workspace: AnalyzeWorkspaceStore,
  contextStore: AnalysisContextStore,
  source: AnalysisSource | null,
  deps: OpenAnalyzeForSourceDeps,
  inspectionOnly = false,
) {
  const capturedWorkspaceGen = workspace.getResetGeneration();
  const capturedContextGen = contextStore.getResetGeneration();
  const capturedOwnerKey = workspace.get().documentOwnerKey;
  const capturedWorkspaceSeq = (openSequenceByWorkspace.get(workspace) ?? 0) + 1;
  if (!inspectionOnly) openSequenceByWorkspace.set(workspace, capturedWorkspaceSeq);
  const capturedContextSeq = (openSequenceByContext.get(contextStore) ?? 0) + 1;
  if (!inspectionOnly) openSequenceByContext.set(contextStore, capturedContextSeq);
  // Restoring a file tab reads metadata through the sessionless client. A live
  // simulation can finish connecting in the background without owning that file.
  const standaloneRead = inspectionOnly && source?.kind === "standalone-file" &&
    capturedOwnerKey?.startsWith("analyze-tab:");
  const capturedApiInstance = deps.api?.getExpectedApiInstance?.() ?? null;
  const capturedBaseUrl = deps.api?.getBaseUrl?.() ?? null;
  const capturedSessionId = deps.api?.getActiveSessionId?.() ?? null;
  const capturedSessionScopeKey = deps.api?.getSessionScopeKey?.() ?? null;
  const embeddedActiveStudyScope =
    source?.kind === "active-study"
      ? extractActiveStudySourceIdentity(source).sessionScopeKey
      : null;

  return (): boolean => {
    if (workspace.getResetGeneration() !== capturedWorkspaceGen) return false;
    if (contextStore.getResetGeneration() !== capturedContextGen) return false;
    if (workspace.get().documentOwnerKey !== capturedOwnerKey) return false;
    if (!inspectionOnly && openSequenceByWorkspace.get(workspace) !== capturedWorkspaceSeq) return false;
    if (!inspectionOnly && openSequenceByContext.get(contextStore) !== capturedContextSeq) return false;
    if (deps.api) {
      if ((deps.api.getBaseUrl?.() ?? null) !== capturedBaseUrl) return false;
      if (standaloneRead) {
        if ((deps.api.getExpectedApiInstance?.() ?? null) !== capturedApiInstance) return false;
      } else {
        if ((deps.api.getActiveSessionId?.() ?? null) !== capturedSessionId) return false;
        const liveScopeKey = deps.api.getSessionScopeKey?.() ?? null;
        if (liveScopeKey !== capturedSessionScopeKey) return false;
        if (embeddedActiveStudyScope && liveScopeKey && embeddedActiveStudyScope !== liveScopeKey) return false;
      }
    }
    if (deps.shouldApply && !deps.shouldApply()) return false;
    return true;
  };
}

function deriveSpatialAxisCount(
  datasets: readonly AnalysisDatasetDescriptor[] | null,
  capabilities: AnalysisSourceCapabilities | null,
): number | null {
  const kinds = new Set([
    ...(capabilities?.availableDatasets ?? []),
    ...(datasets?.map((d) => d.kind) ?? []),
  ]);
  if (kinds.has("dsf_3d") || kinds.has("dispersion_2d_ifc")) return 2;
  if (kinds.has("dsf_1d") || kinds.has("dispersion_1d")) return 1;
  if (capabilities?.supportsSpatial3D) return 3;
  if (capabilities?.supportsSpatial2D) return 2;
  return null;
}

function sourceDiscretization(
  source: AnalysisSource | null | undefined,
): "fdm" | "fem" | undefined {
  if (!source) return undefined;
  return source.kind === "active-study" || source.kind === "saved-run"
    ? source.discretization
    : undefined;
}

function resolvePrimaryTrajectoryPath(
  source: AnalysisSource,
  datasets: readonly AnalysisDatasetDescriptor[] | null,
): { readonly path: string; readonly arrayName: string | null } | null {
  if (source.kind === "standalone-file" && source.path.trim().length > 0) {
    return { path: source.path, arrayName: source.arrayName ?? null };
  }
  const trajDataset = datasets?.find(
    (d) =>
      d.kind === "time_trajectory" &&
      typeof d.provenance?.path === "string" &&
      d.provenance.path.trim().length > 0,
  );
  if (trajDataset && typeof trajDataset.provenance?.path === "string") {
    return {
      path: trajDataset.provenance.path,
      arrayName:
        typeof trajDataset.provenance?.selectedArray === "string"
          ? trajDataset.provenance.selectedArray
          : null,
    };
  }
  if (source.kind === "folder-batch" && source.memberPaths.length > 0) {
    const first = source.memberPaths[0]?.trim();
    if (first) return { path: first, arrayName: null };
  }
  return null;
}

function normalizeMetadataDiscretization(
  raw: string | undefined | null,
): "fdm" | "fdm_multilayer" | "fem_nodal" | "sample_only" | null {
  if (
    raw === "fdm" ||
    raw === "fdm_multilayer" ||
    raw === "fem_nodal" ||
    raw === "sample_only"
  ) {
    return raw;
  }
  return null;
}

/**
 * Intent 1: `Open in Analyze` (`analyze.openSource`, Spec 36 §3).
 *
 * - Registers & selects the Data Source idempotently (same run/stage/revision -> same source).
 * - Triggers ONLY read-only metadata/dataset/target_catalog inspection + read-only sidecar
 *   hydration if `.fullmag-analysis.json` exists in the opened folder (ZERO compute requests!).
 * - NEVER auto-selects a computation method or creates an analysis instance.
 * - Drops delayed inspection responses if project/session/document changed mid-flight.
 */
export async function openAnalyzeSource(
  input: OpenAnalyzeSourceInput,
  deps: OpenAnalyzeForSourceDeps = {},
): Promise<OpenAnalyzeSourceOutcome> {
  const workspace = deps.analyzeWorkspace ?? analyzeWorkspaceStore;
  const contextStore = deps.analysisContext ?? analysisContextStore;
  const normalizedSource = normalizeActiveStudySourceForApi(input.source, deps.api);
  const isCurrentDocument = captureGuardSnapshot(workspace, contextStore, normalizedSource, deps, input.inspectionOnly);

  const canonical = workspace.registerSource(normalizedSource, {
    revision: input.revision ?? null,
    select: !input.inspectionOnly && !input.preserveDrawerView,
  });
  if (!input.inspectionOnly) contextStore.setActiveSource(canonical);
  if (!input.inspectionOnly && !input.preserveDrawerView) {
    activateAnalyzeSurface(deps.layout);
  }

  const sidecarFolder = input.inspectionOnly ? null : resolveFolderPathForSource(canonical);
  if (sidecarFolder && !workspace.get().sidecarMeta.folderPath) {
    workspace.setSidecarMeta({ folderPath: sidecarFolder });
  }

  if (input.skipInspection) {
    return { source: canonical, inspection: workspace.get().sourceInspections[canonical.id] ?? null };
  }

  workspace.setSourceInspection(canonical.id, {
    status: "inspecting",
    capabilities: null,
    datasets: null,
    isFemNodalTrajectory: sourceDiscretization(canonical) === "fem",
    spatialAxisCount: null,
    isPartial: canonical.kind === "active-study" && canonical.status === "partial",
    isSynthetic: false,
    inspectedRevision: input.revision ?? null,
    errorMessage: null,
  });

  const pending = workspace.get().sourceInspections[canonical.id];
  const isStillCurrent = () =>
    isCurrentDocument() && workspace.get().sourceInspections[canonical.id] === pending;
  // Reuse a single metadata response for both the standalone descriptor
  // and its target catalog. A failed read cannot establish a Ready dataset.
  const inspect = deps.inspectTrajectory ?? ((request: TrajectoryInspectRequest) =>
    createTrajectoryPostprocessingClient({
      api: deps.api, sessionless: true, fallbackToLocal: false,
    }).inspectTrajectory(request) as Promise<TrajectoryInspectWithTarget>);
  let fileInspection: Promise<TrajectoryInspectWithTarget> | undefined;
  const adapters = deps.adapterRegistry ?? (canonical.kind === "standalone-file"
    ? createAnalysisSourceAdapterRegistry({
        api: deps.api, derivedRegistry: deps.derivedRegistry,
        inspectTrajectory: (request) => (fileInspection ??= inspect(request)),
      })
    : getAnalysisSourceAdapterRegistryForApi(deps.api, undefined, deps.derivedRegistry));

  let capabilities: AnalysisSourceCapabilities | null = null;
  let datasets: readonly AnalysisDatasetDescriptor[] | null = null;
  let errorMessage: string | null = null;
  try {
    datasets = await adapters.listDatasets(canonical);
    capabilities = deps.adapterRegistry
      ? await adapters.inspectCapabilities(canonical)
      : deriveCapabilitiesFromDatasets(canonical, datasets);
  } catch (error) {
    datasets = [];
    errorMessage =
      error instanceof Error ? error.message : "Failed to inspect source metadata.";
  }

  // Stale-inspection guard: delayed inspection after project/session switch must NEVER mutate selection or state.
  if (!isStillCurrent()) {
    return { source: canonical, cancelled: true };
  }

  // Read-only trajectory inspection to populate authoritative `target_catalog` & `simulation_provenance` (0 compute).
  const trajCandidate = resolvePrimaryTrajectoryPath(canonical, datasets);
  let trajectoryInspect: TrajectoryInspectWithTarget | null = null;
  if (!errorMessage && trajCandidate && (fileInspection || deps.inspectTrajectory || deps.api)) {
    try {
      trajectoryInspect = await (fileInspection ?? inspect({
        path: trajCandidate.path,
        array_name: trajCandidate.arrayName,
      }));
    } catch {
      // Non-fatal: metadata preview/target catalog may be unavailable offline or for non-trajectory folders.
      trajectoryInspect = null;
    }
    if (!isStillCurrent()) {
      return { source: canonical, cancelled: true };
    }
  }

  const confirmedRevision =
    input.revision ??
    datasets?.find((d) => d.revision && d.revision.trim().length > 0)?.revision ??
    null;
  const isSynthetic = Boolean(
    trajectoryInspect?.synthetic_fallback === true ||
      (datasets && datasets.length > 0 && datasets.every((d) => d.provenance?.isSynthetic === true)),
  );
  const targetCatalog = resolveInspectedTargetCatalog(trajectoryInspect);
  const simulationProvenance = trajectoryInspect?.simulation_provenance ?? null;
  const isFemNodal =
    sourceDiscretization(canonical) === "fem" ||
    capabilities?.discretization === "fem" ||
    targetCatalog?.discretization === "fem_nodal" ||
    trajectoryInspect?.axis_order === "fem_nodal";

  const inspection: SourceInspectionRecord = {
    status: errorMessage ? "error" : "ready",
    capabilities,
    datasets,
    isFemNodalTrajectory: isFemNodal,
    spatialAxisCount: deriveSpatialAxisCount(datasets, capabilities),
    isPartial: Boolean(
      capabilities?.isPartial ||
        (canonical.kind === "active-study" &&
          (canonical.status === "running" || canonical.status === "partial")),
    ),
    isSynthetic,
    inspectedRevision: confirmedRevision,
    errorMessage,
    trajectoryPath: errorMessage ? null : trajCandidate?.path ?? null,
    trajectoryInspect,
    targetCatalog,
    simulationProvenance,
    ...(trajectoryInspect
      ? {
          metadata: {
            dtS: trajectoryInspect.dt_s,
            nyquistHz: trajectoryInspect.nyquist_hz,
            kMaxRadPerM: trajectoryInspect.k_max_rad_per_m,
            uniformSampling: trajectoryInspect.uniform_sampling,
            sampleCount: trajectoryInspect.total_frames ?? null,
            domainCount: targetCatalog?.objects?.length ?? null,
            discretization: normalizeMetadataDiscretization(
              targetCatalog?.discretization,
            ),
          },
        }
      : {}),
  };

  workspace.setSourceInspection(canonical.id, inspection);

  // Read-only `.fullmag-analysis.json` v2 sidecar hydration on folder open (ZERO compute calls!).
  let hydratedFromSidecar = false;
  let sidecarRevision: number | null = workspace.get().sidecarMeta.revision;
  const sidecarClient = deps.sidecarApi ?? deps.api;
  if (sidecarFolder && sidecarClient && input.skipSidecarHydrate !== true) {
    try {
      const loaded = await loadAnalyzeWorkspaceFromSidecar(sidecarClient, sidecarFolder);
      if (!isCurrentDocument()) {
        return { source: canonical, cancelled: true };
      }
      if (loaded.found) {
        workspace.hydratePersistedWorkspace(
          {
            sources: loaded.sources,
            sourceRevisions: loaded.sourceRevisions,
            folders: loaded.folders,
            analyticalModels: loaded.analyticalModels,
            instances: loaded.instances,
          },
          {
            folderPath: sidecarFolder,
            revision: loaded.revision,
          },
        );
        // Share freshly inspected target_catalog with any hydrated source matching the same path/folder.
        for (const hydratedSrc of loaded.sources) {
          if (hydratedSrc.id === canonical.id) continue;
          const hydratedFolder = resolveFolderPathForSource(hydratedSrc);
          const sameTrajectory =
            hydratedSrc.kind === "standalone-file" &&
            trajCandidate?.path &&
            hydratedSrc.path === trajCandidate.path;
          if (sameTrajectory || (hydratedFolder && hydratedFolder === sidecarFolder)) {
            workspace.setSourceInspection(hydratedSrc.id, inspection);
          }
        }
        hydratedFromSidecar = true;
        sidecarRevision = loaded.revision;
      } else {
        workspace.setSidecarMeta({ folderPath: sidecarFolder });
      }
    } catch {
      // Sidecar may be unavailable or restricted; never block opening the Data Source itself.
    }
  }

  return {
    source: canonical,
    inspection,
    hydratedFromSidecar,
    sidecarRevision,
  };
}

function hasLiveScenePostprocessingApi(
  api: ControlRoomApiTargetLike | undefined,
): api is ControlRoomApiTargetLike & AnalyzeSceneDefinitionsApiLike {
  if (!api || typeof api !== "object") return false;
  const defs = (
    api as {
      analysis?: {
        postprocessing?: {
          definitions?: { list?: unknown; create?: unknown; patch?: unknown; remove?: unknown };
        };
      };
    }
  ).analysis?.postprocessing?.definitions;
  return (
    typeof defs?.list === "function" &&
    typeof defs?.create === "function" &&
    typeof defs?.patch === "function" &&
    typeof defs?.remove === "function"
  );
}

/**
 * Explicitly saves the current `AnalyzeWorkspaceStore` state to either:
 * 1. `<folderPath>/.fullmag-analysis.json` v2 sidecar (folder/saved-run/standalone-file sources), or
 * 2. Live session scene `PostprocessingDefinition` records (live-session active study).
 *
 * Never silently falls back to `localStorage` for v2 records (Spec 36 §8).
 */
export async function saveAnalyzeWorkspace(
  deps: OpenAnalyzeForSourceDeps & { readonly folderPath?: string | null } = {},
): Promise<SaveAnalyzeWorkspaceOutcome> {
  const workspace = deps.analyzeWorkspace ?? analyzeWorkspaceStore;
  const runtimeState = workspace.get();
  const sidecarClient = deps.sidecarApi ?? deps.api;

  let resolvedFolderPath =
    deps.folderPath?.trim() || runtimeState.sidecarMeta.folderPath?.trim() || null;
  if (!resolvedFolderPath) {
    for (const src of runtimeState.sources) {
      const candidate = resolveFolderPathForSource(src);
      if (candidate) {
        resolvedFolderPath = candidate;
        break;
      }
    }
  }

  if (resolvedFolderPath && sidecarClient) {
    try {
      const saved = await saveAnalyzeWorkspaceToSidecar(
        sidecarClient,
        resolvedFolderPath,
        workspace.getWorkspaceState(),
        {
          expectedRevision: runtimeState.sidecarMeta.revision ?? undefined,
        },
      );
      workspace.setSidecarMeta({
        folderPath: resolvedFolderPath,
        revision: saved.revision,
        lastSavedAtIso: new Date().toISOString(),
      });
      return {
        ok: true,
        scope: "folder-sidecar",
        folderPath: resolvedFolderPath,
        revision: saved.revision,
      };
    } catch (error) {
      return {
        ok: false,
        scope: "folder-sidecar",
        folderPath: resolvedFolderPath,
        error:
          error instanceof Error
            ? error.message
            : "Failed to save analysis workspace sidecar.",
      };
    }
  }

  if (hasLiveScenePostprocessingApi(deps.api)) {
    try {
      const saved = await saveAnalyzeWorkspaceToScene(
        deps.api,
        workspace.getWorkspaceState(),
        {
          fallbackSource: runtimeState.sources[0],
        },
      );
      workspace.setSidecarMeta({
        lastSavedAtIso: new Date().toISOString(),
      });
      return {
        ok: true,
        scope: "live-scene",
        revision: saved.sceneRevision,
      };
    } catch (error) {
      return {
        ok: false,
        scope: "live-scene",
        error:
          error instanceof Error
            ? error.message
            : "Failed to save analysis workspace into live scene.",
      };
    }
  }

  return {
    ok: false,
    error:
      "Open a simulation folder, trajectory file, or live session before saving the analysis workspace.",
  };
}

/**
 * Intent 2: `Open in Analyze -> <Module>` (`analyze.createDraftInstance`, Spec 36 §3).
 *
 * - Creates a brand-new `draft` instance with explicit inputs (empty inputs allowed
 *   for standalone analytical models / multi-input comparisons).
 * - Repeated invocations intentionally create separate independent draft instances.
 * - ZERO compute requests triggered.
 */
export function createAnalyzeDraftInstance(
  input: CreateDraftInstanceIntentInput,
  deps: OpenAnalyzeForSourceDeps = {},
): CreateDraftInstanceIntentOutcome {
  const workspace = deps.analyzeWorkspace ?? analyzeWorkspaceStore;
  const contextStore = deps.analysisContext ?? analysisContextStore;
  const registry = deps.moduleRegistry ?? ANALYZE_MODULE_REGISTRY;
  const definition = registry.getDefinition(input.moduleId);

  let registeredSource: AnalysisSource | null = null;
  if (input.source) {
    const normalized = normalizeActiveStudySourceForApi(input.source, deps.api);
    registeredSource = workspace.registerSource(normalized, {
      revision: input.sourceRevision ?? null,
      select: false,
    });
  }

  const resolvedRevision =
    input.sourceRevision ??
    (registeredSource ? workspace.get().sourceRevisions[registeredSource.id] ?? null : null);

  const explicitBindings: AnalysisInputBinding[] = input.inputBindings
    ? [...input.inputBindings]
    : registeredSource && resolvedRevision
      ? [
          {
            kind: "source_dataset",
            runId:
              registeredSource.kind === "active-study" || registeredSource.kind === "saved-run"
                ? registeredSource.runId
                : registeredSource.id,
            datasetId: registeredSource.id,
            datasetRevision: resolvedRevision,
            sourceId: registeredSource.id,
            role: definition?.inputRoles[0]?.role ?? "primary",
            label: registeredSource.label,
          },
        ]
      : [];

  const views: AnalysisViewNode[] = definition
    ? definition.viewKinds.map((vk) => ({
        viewId: `view-${vk.id}-${Date.now().toString(36)}`,
        kind: vk.id,
        label: vk.label,
        outputKey: vk.outputKey,
        requiresCompute: vk.requiresComputeByDefault,
      }))
    : [
        {
          viewId: `view-primary-${Date.now().toString(36)}`,
          kind: "primary",
          label: "Primary",
          outputKey: "primary",
          requiresCompute: true,
        },
      ];

  const baseTitle = definition?.title ?? input.moduleId.replace(/^analysis\./, "");
  const label =
    input.label?.trim() ||
    (registeredSource ? `${baseTitle} · ${registeredSource.label}` : baseTitle);

  const sourceRecord = registeredSource && definition?.requiredDatasetKinds.includes("time_trajectory")
    ? workspace.get().sourceInspections[registeredSource.id] : undefined;
  const recording = isSignalAnalysis(input.moduleId)
    ? resolveSignalRecording(registeredSource, sourceRecord, input.draftParams, explicitBindings) : null;
  const targetCatalog = (recording ? recording.inspection : sourceRecord)?.targetCatalog;
  const instance = workspace.createDraftInstance({
    moduleId: input.moduleId,
    label,
    sourceId: registeredSource?.id ?? null,
    sourceRevision: resolvedRevision,
    folderId: input.folderId ?? null,
    inputBindings: explicitBindings,
    targetScope: input.targetScope ?? (targetCatalog ? createDefaultTargetScopeFromCatalog(targetCatalog) : undefined),
    draftParams: {
      ...(definition?.defaultDraftParams ?? {}),
      ...(input.draftParams ?? {}),
      ...(recording?.arrayName ? { arrayName: recording.arrayName } : {}),
    },
    views,
    activeViewId: views[0]?.viewId ?? null,
    select: true,
  });

  if (registeredSource) {
    contextStore.applyOpenTarget({
      source: registeredSource,
      moduleId: registry.resolveLegacyPluginId(input.moduleId),
      viewSurface: input.viewSurface ?? "charts",
      splitMode: input.splitMode ?? "solo",
      rightToolId: input.rightToolId ?? ANALYZE_NODE_INSPECTOR_TOOL_ID,
    });
  } else {
    contextStore.setActiveModuleId(registry.resolveLegacyPluginId(input.moduleId));
    contextStore.setActiveRightToolId(
      registry.resolveLegacyPluginId(input.moduleId),
      input.rightToolId ?? ANALYZE_NODE_INSPECTOR_TOOL_ID,
    );
  }

  analyzeShellState.setRightAnalyzeToolActive(true);
  activateAnalyzeSurface(deps.layout);

  if (registeredSource) {
    deps.onOpened?.({
      source: registeredSource,
      moduleId: input.moduleId,
      instanceId: instance.instanceId,
    });
  }

  return { instance, source: registeredSource };
}

/**
 * Intent 3: `Open saved analysis` (`analyze.openSavedAnalysis`, Spec 36 §3).
 *
 * - Idempotently selects an already-loaded saved instance by `instanceId` WITHOUT
 *   overwriting unsaved local `draftParams`, or restores `savedInstance` cleanly.
 * - ZERO compute requests triggered.
 * - Surfaces explicit missing-input notice if the referenced input is unavailable.
 */
export function openSavedAnalysis(
  input: OpenSavedAnalysisIntentInput,
  deps: OpenAnalyzeForSourceDeps = {},
): OpenSavedAnalysisIntentOutcome {
  const workspace = deps.analyzeWorkspace ?? analyzeWorkspaceStore;
  const contextStore = deps.analysisContext ?? analysisContextStore;
  const registry = deps.moduleRegistry ?? ANALYZE_MODULE_REGISTRY;

  if (input.source) {
    workspace.registerSource(normalizeActiveStudySourceForApi(input.source, deps.api), {
      select: false,
    });
  }

  const existing = workspace.get().instances.find((item) => item.instanceId === input.instanceId);
  let resolved: AnalysisInstance | null = null;
  if (existing) {
    workspace.select({
      kind: "analysis-instance",
      instanceId: existing.instanceId,
      viewId: input.viewId !== undefined ? input.viewId : existing.activeViewId,
    });
    resolved = existing;
  } else if (input.savedInstance) {
    resolved = workspace.restoreSavedInstance(input.savedInstance, {
      viewId: input.viewId,
      select: true,
    });
  } else {
    workspace.setOpenNotice({
      code: "missing_result_artifact",
      title: "Saved analysis not found",
      message: `Saved analysis "${input.instanceId}" is not available in this document.`,
      requestedId: input.instanceId,
    });
    activateAnalyzeSurface(deps.layout);
    return { instance: null, missingInstance: true };
  }

  const missingInput =
    Boolean(input.missingInputReason) ||
    (resolved.sourceId !== null &&
      !workspace.get().sources.some((src) => src.id === resolved.sourceId));

  if (missingInput) {
    workspace.setOpenNotice({
      code: "missing_input_source",
      title: "Input source missing",
      message:
        input.missingInputReason ??
        `Source "${resolved.sourceId ?? ""}" is missing. Relink a compatible data source before running Compute.`,
      requestedId: resolved.sourceId ?? resolved.instanceId,
    });
  } else {
    workspace.clearOpenNotice();
  }

  const boundSource = resolved.sourceId
    ? workspace.get().sources.find((s) => s.id === resolved.sourceId) ?? null
    : null;
  if (boundSource) {
    contextStore.applyOpenTarget({
      source: boundSource,
      moduleId: registry.resolveLegacyPluginId(resolved.moduleId),
      rightToolId: ANALYZE_NODE_INSPECTOR_TOOL_ID,
    });
  } else {
    contextStore.setActiveModuleId(registry.resolveLegacyPluginId(resolved.moduleId));
  }

  analyzeShellState.setRightAnalyzeToolActive(true);
  activateAnalyzeSurface(deps.layout);

  return { instance: resolved, missingInput };
}

/**
 * Intent 4: `Open result` (`analyze.openResult`, Spec 36 §3).
 *
 * - Idempotently opens the exact revision of an existing stage result or instance
 *   output and selects the requested view.
 * - NEVER substitutes a newer result revision and NEVER triggers recomputation.
 * - Reports an explicit diagnostic citing the exact requested ID/revision when absent.
 */
export function openAnalyzeResult(
  input: OpenAnalyzeResultIntentInput,
  deps: OpenAnalyzeForSourceDeps = {},
): OpenAnalyzeResultIntentOutcome {
  const workspace = deps.analyzeWorkspace ?? analyzeWorkspaceStore;
  const contextStore = deps.analysisContext ?? analysisContextStore;
  const registry = deps.moduleRegistry ?? ANALYZE_MODULE_REGISTRY;
  const normalizedSource = normalizeActiveStudySourceForApi(input.source, deps.api);

  // An explicit saved Study product is a read-only Solver Results selection.
  // Validate the pin before registration so a bad request cannot rebind a source.
  const product = input.viewId;
  const pinned = normalizedSource.kind === "saved-run" &&
    (product === "magnetization" || product === "saved_fields" || product === "time_traces")
    ? normalizedSource.studyStageResult : undefined;
  const stageId = pinned?.authored_stage_id ?? pinned?.source.step_id;
  if (pinned && normalizedSource.kind === "saved-run") {
    const field = input.activeResultFieldRef;
    const digest = (value: string) => value.replace(/^sha256:/, "");
    if (input.artifactMissing || !stageId || !pinned.artifact_id || !pinned.artifact_sha256 ||
        pinned.artifact_id !== input.resultId || pinned.source.run_id !== normalizedSource.runId ||
        (normalizedSource.projectId && normalizedSource.projectId !== pinned.project_id) ||
        (input.focus?.stageId && input.focus.stageId !== stageId) ||
        [input.datasetRevision, input.focus?.datasetRevision, field?.datasetRevision].some(
          (value) => value !== undefined && digest(value) !== digest(pinned.artifact_sha256),
        ) ||
        (field && (!field.studyStageResult || studyResultCacheKey(field.studyStageResult) !== studyResultCacheKey(pinned)))) {
      workspace.select({ kind: "none" });
      workspace.setOpenNotice({
        code: "missing_result_artifact",
        title: "Saved Study artifact unavailable",
        message: input.missingArtifactReason ??
          `The selected Study result does not match artifact "${input.resultId}" at revision "${input.datasetRevision ?? pinned.artifact_sha256}".`,
        requestedId: input.resultId,
        requestedRevision: input.datasetRevision,
      });
      contextStore.setViewSurface("charts");
      contextStore.setSplitMode("solo");
      activateAnalyzeSurface(deps.layout);
      return { instance: null, source: normalizedSource, missingArtifact: true };
    }
  }

  const canonicalSource = workspace.registerSource(normalizedSource, {
    revision: pinned?.artifact_sha256 ?? input.datasetRevision ?? null,
    select: false,
  });

  if (input.artifactMissing) {
    workspace.select({ kind: "source", sourceId: canonicalSource.id });
    workspace.setOpenNotice({
      code: "missing_result_artifact",
      title: "Requested result artifact is unavailable",
      message:
        input.missingArtifactReason ??
        `Result "${input.resultId}"${input.datasetRevision ? ` (revision ${input.datasetRevision})` : ""} could not be found. Newer revisions are not substituted automatically.`,
      requestedId: input.resultId,
      requestedRevision: input.datasetRevision,
    });
    contextStore.setActiveSource(canonicalSource);
    activateAnalyzeSurface(deps.layout);
    return { instance: null, source: canonicalSource, missingArtifact: true };
  }

  if (pinned && stageId) {
    workspace.clearOpenNotice();
    workspace.select({ kind: "solver-result", sourceId: canonicalSource.id, stageId, productId: product });
    contextStore.applyOpenTarget({
      source: canonicalSource,
      moduleId: "analysis.time-traces",
      viewSurface: input.viewSurface ?? "charts",
      splitMode: "solo",
      focus: { ...input.focus, stageId },
      activeResultFieldRef: input.activeResultFieldRef ?? null,
      availableSpatialQuantities: input.availableSpatialQuantities ?? [],
    });
    activateAnalyzeSurface(deps.layout);
    return { instance: null, source: canonicalSource };
  }

  const deterministicInstanceId = `result:${input.resultId}${input.datasetRevision ? `@${input.datasetRevision}` : ""}`;
  const existing = workspace.get().instances.find(
    (item) =>
      item.instanceId === deterministicInstanceId ||
      (input.datasetId &&
        item.resultDatasetId === input.datasetId &&
        (!input.datasetRevision || item.sourceRevision === input.datasetRevision)),
  );

  const moduleId: AnalyzeModuleId = input.moduleId ?? "analysis.runs";
  const viewId = input.viewId ?? `view:${input.resultId}`;

  let instance: AnalysisInstance;
  if (existing) {
    const resolvedViewId = existing.views.some((v) => v.viewId === viewId)
      ? viewId
      : (existing.activeViewId ?? existing.views[0]?.viewId ?? null);
    workspace.select({
      kind: "analysis-instance",
      instanceId: existing.instanceId,
      viewId: resolvedViewId,
    });
    instance = existing;
  } else {
    const resultView: AnalysisViewNode = {
      viewId,
      kind: input.viewKind ?? "result",
      label: input.viewLabel ?? input.label ?? "Result",
      outputKey: input.outputKey ?? input.resultId,
      requiresCompute: false,
      datasetId: input.datasetId ?? input.derivedDatasetId ?? input.resultId,
      outputRevision: input.datasetRevision ?? null,
      fieldRefId: input.activeResultFieldRef?.id ?? null,
      ...(input.sampleId ? { sampleId: input.sampleId } : {}),
      ...(input.itemId ? { itemId: input.itemId } : {}),
      ...(input.branchId ? { branchId: input.branchId } : {}),
      ...(input.fieldId ? { fieldId: input.fieldId } : {}),
      ...(input.modeId ? { modeId: input.modeId } : {}),
    };
    const binding: AnalysisInputBinding = {
      kind: "source_dataset",
      runId:
        canonicalSource.kind === "active-study" || canonicalSource.kind === "saved-run"
          ? canonicalSource.runId
          : canonicalSource.id,
      datasetId: input.datasetId ?? input.resultId,
      datasetRevision: input.datasetRevision ?? "published",
      sourceId: canonicalSource.id,
      role: "result",
      ...(input.sampleId ? { sampleId: input.sampleId } : {}),
      ...(input.itemId ? { itemId: input.itemId } : {}),
      ...(input.branchId ? { branchId: input.branchId } : {}),
      ...(input.fieldId ? { fieldId: input.fieldId } : {}),
      ...(input.modeId ? { modeId: input.modeId } : {}),
      label: input.label ?? canonicalSource.label,
    };

    const ts = new Date().toISOString();
    instance = workspace.restoreSavedInstance(
      {
        instanceId: deterministicInstanceId,
        moduleId,
        label: input.label ?? canonicalSource.label,
        folderId: null,
        sortOrder: workspace.get().instances.length,
        sourceId: canonicalSource.id,
        sourceRevision: input.datasetRevision ?? null,
        inputBindings: [binding],
        targetScope: { kind: "entire_domain" },
        draftParams: {},
        committedParams: {},
        committedSnapshot: {
          params: {},
          targetScope: { kind: "entire_domain" },
          sourceId: canonicalSource.id,
          sourceRevision: input.datasetRevision ?? null,
          inputBindings: [binding],
          operation: "open_result",
          computeRevision: 1,
          resultDatasetId: input.datasetId ?? input.derivedDatasetId ?? input.resultId,
          resultRevision: 1,
          computedAtIso: ts,
        },
        activeAttempt: null,
        computeRevision: 1,
        status: "ready",
        staleReason: null,
        resultDatasetId: input.datasetId ?? input.derivedDatasetId ?? input.resultId,
        resultRevision: 1,
        views: [resultView],
        activeViewId: resultView.viewId,
        analyticalRefs: [],
        presentation: {},
        lastError: null,
        createdAtIso: ts,
        updatedAtIso: ts,
      },
      { viewId: resultView.viewId, select: true },
    );
  }

  workspace.clearOpenNotice();
  contextStore.applyOpenTarget({
    source: canonicalSource,
    moduleId: registry.resolveLegacyPluginId(moduleId),
    ...(input.derivedDatasetId !== undefined ? { derivedDatasetId: input.derivedDatasetId } : {}),
    ...(input.parametricCubeDatasetId !== undefined
      ? { parametricCubeDatasetId: input.parametricCubeDatasetId }
      : {}),
    ...(input.focus !== undefined ? { focus: input.focus } : {}),
    ...(input.viewSurface !== undefined ? { viewSurface: input.viewSurface } : {}),
    ...(input.splitMode !== undefined ? { splitMode: input.splitMode } : {}),
    ...(input.rightToolId !== undefined ? { rightToolId: input.rightToolId } : {}),
    ...(input.activeResultFieldRef !== undefined
      ? { activeResultFieldRef: input.activeResultFieldRef }
      : {}),
    ...(input.availableSpatialQuantities !== undefined
      ? { availableSpatialQuantities: input.availableSpatialQuantities }
      : {}),
  });

  activateAnalyzeSurface(deps.layout);
  deps.onOpened?.({
    source: canonicalSource,
    moduleId,
    instanceId: instance.instanceId,
  });

  return { instance, source: canonicalSource };
}

/**
 * Intent 5: `Add from template` (`analyze.instantiateTemplate`, Spec 36 §3).
 *
 * - Atomically creates a new folder, fresh instance IDs, and mapped internal
 *   draft bindings in ONE transaction.
 * - Repeated invocations create independent copies.
 * - Structural errors roll back with zero partial state mutations.
 * - ZERO compute requests scheduled.
 */
export function instantiateAnalyzeTemplate(
  input: InstantiateTemplateIntentInput,
  deps: OpenAnalyzeForSourceDeps = {},
): InstantiateTemplateIntentOutcome {
  const workspace = deps.analyzeWorkspace ?? analyzeWorkspaceStore;
  const registry = deps.moduleRegistry ?? ANALYZE_MODULE_REGISTRY;
  const template =
    input.template ??
    (input.templateId ? findStarterTemplate(input.templateId) : undefined);

  if (!template) {
    return {
      ok: false,
      error: `Template "${input.templateId ?? ""}" was not found.`,
    };
  }

  let registeredSource: AnalysisSource | null = null;
  if (input.source) {
    registeredSource = workspace.registerSource(
      normalizeActiveStudySourceForApi(input.source, deps.api),
      { revision: input.sourceRevision ?? null, select: false },
    );
  }

  const result = workspace.instantiateTemplate(template, {
    source: registeredSource,
    sourceRevision: input.sourceRevision,
    folderLabel: input.folderLabel,
    parentFolderId: input.parentFolderId ?? null,
    targetScope: input.targetScope,
    isModuleRegistered: (moduleId) => Boolean(registry.getDefinition(moduleId) || registry.getManifest(moduleId)),
  });

  if (!result.ok) {
    return { ok: false, error: result.error };
  }

  activateAnalyzeSurface(deps.layout);
  return {
    ok: true,
    folderId: result.folder.folderId,
    instanceIds: result.instances.map((i) => i.instanceId),
    warnings: result.warnings,
  };
}

/**
 * Legacy compatibility bridge for `analyze.openForSource`.
 *
 * Routes cleanly to the 5 Spec 36 §3 intents while preserving existing caller
 * expectations and stale-session guards with ZERO automatic compute execution.
 */
export async function openAnalyzeForSource(
  input: OpenAnalyzeForSourceInput,
  deps: OpenAnalyzeForSourceDeps = {},
): Promise<OpenAnalyzeForSourceOutcome> {
  const workspace = deps.analyzeWorkspace ?? analyzeWorkspaceStore;
  const store = deps.analysisContext ?? analysisContextStore;
  const normalizedSource = normalizeActiveStudySourceForApi(input.source, deps.api);
  const isTargetStillCurrent = captureGuardSnapshot(workspace, store, normalizedSource, deps);

  // Explorer and Study link to an authored stage. Such a shortcut has no
  // independent result dataset and must not allocate a postprocessing instance.
  const stageId = input.focus?.stageId;
  if (input.source.kind === "active-study" && normalizedSource.kind === "active-study" &&
      stageId && normalizedSource.stageId === stageId &&
      input.moduleId && !input.activeResultFieldRef && !input.derivedDatasetId && !input.datasetRevision &&
      !input.parametricCubeDatasetId && !input.viewId && !input.instanceId &&
      ((input.openIntent === "open-source" && input.moduleId === "analysis.time-traces") ||
       (input.openIntent === "open-result" && input.resultId === `${input.moduleId}:${stageId}`))) {
    const activeSession = deps.api?.getActiveSessionId?.();
    const scope = deps.api?.getSessionScopeKey?.();
    const origin = extractActiveStudySourceIdentity(input.source);
    if ((activeSession && normalizedSource.sessionId !== activeSession) ||
        (scope && origin.sessionScopeKey && scope !== origin.sessionScopeKey)) {
      return { source: normalizedSource, moduleId: input.moduleId, cancelled: true };
    }

    const current = workspace.get();
    const implicitRun = normalizedSource.runId === "current";
    const sourceId = implicitRun
      ? current.solverResults.find((node) => !node.isArchiveBacked && node.stageId === stageId)?.sourceId
      : normalizedSource.id;
    const existing = current.sources.find((source) => source.id === sourceId &&
      source.kind === "active-study" && source.sessionId === normalizedSource.sessionId &&
      (!scope || extractActiveStudySourceIdentity(source).sessionScopeKey === scope));
    const source = existing ?? workspace.registerSource({
      ...normalizedSource,
      // Stage identity belongs to the selection, so one run can serve many stages.
      stageId: undefined,
      ...(implicitRun ? {
        id: buildActiveStudySourceId({
          apiBaseUrl: deps.api?.getBaseUrl?.() ?? origin.apiBaseUrl,
          sessionId: normalizedSource.sessionId,
          sessionScopeKey: scope ?? origin.sessionScopeKey,
          runId: "pending-study",
        }),
        runId: "pending-study",
      } : {}),
    }, { select: false, replacePending: true });
    workspace.clearOpenNotice();
    workspace.select({ kind: "solver-result", sourceId: source.id, stageId });
    store.applyOpenTarget({
      source, moduleId: input.moduleId, focus: input.focus,
      viewSurface: input.viewSurface ?? "charts", splitMode: input.splitMode ?? "solo",
      rightToolId: input.rightToolId, activeResultFieldRef: null, availableSpatialQuantities: [],
    });
    activateAnalyzeSurface(deps.layout);
    return { source, moduleId: input.moduleId, instanceId: null };
  }

  // Explicit intent dispatch first
  if (input.openIntent === "open-source") {
    const targetModuleId = input.moduleId ?? "analysis.runs";
    const res = await openAnalyzeSource({ source: normalizedSource }, deps);
    if (!res.cancelled) {
      store.setActiveModuleId(targetModuleId);
      if (input.rightToolId !== undefined) {
        store.setActiveRightToolId(targetModuleId, input.rightToolId);
      }
    }
    return {
      source: res.source,
      moduleId: targetModuleId,
      cancelled: res.cancelled,
    };
  }
  if (input.openIntent === "create-draft" && input.moduleId) {
    const res = createAnalyzeDraftInstance(
      {
        moduleId: input.moduleId,
        source: normalizedSource,
        viewSurface: input.viewSurface,
        splitMode: input.splitMode,
        rightToolId: input.rightToolId,
      },
      deps,
    );
    return {
      source: res.source ?? normalizedSource,
      moduleId: input.moduleId,
      instanceId: res.instance.instanceId,
    };
  }
  if (input.openIntent === "open-saved" && input.instanceId) {
    const res = openSavedAnalysis(
      { instanceId: input.instanceId, source: normalizedSource, viewId: input.viewId },
      deps,
    );
    return {
      source: normalizedSource,
      moduleId: res.instance?.moduleId ?? input.moduleId ?? "analysis.runs",
      instanceId: res.instance?.instanceId ?? null,
    };
  }
  if (
    input.openIntent === "open-result" ||
    input.activeResultFieldRef !== undefined ||
    input.derivedDatasetId !== undefined ||
    input.parametricCubeDatasetId !== undefined ||
    (normalizedSource.kind === "saved-run" && Boolean(normalizedSource.studyStageResult))
  ) {
    const res = openAnalyzeResult(
      {
        source: normalizedSource,
        resultId:
          input.resultId ??
          input.derivedDatasetId ??
          input.parametricCubeDatasetId ??
          input.activeResultFieldRef?.id ??
          normalizedSource.id,
        moduleId: input.moduleId,
        datasetId: input.derivedDatasetId ?? input.parametricCubeDatasetId ?? undefined,
        datasetRevision: input.datasetRevision ?? input.focus?.datasetRevision,
        viewId: input.viewId,
        focus: input.focus,
        viewSurface: input.viewSurface,
        splitMode: input.splitMode,
        rightToolId: input.rightToolId,
        activeResultFieldRef: input.activeResultFieldRef,
        availableSpatialQuantities: input.availableSpatialQuantities,
        derivedDatasetId: input.derivedDatasetId,
        parametricCubeDatasetId: input.parametricCubeDatasetId,
      },
      deps,
    );
    return {
      source: res.source,
      moduleId: input.moduleId ?? res.instance?.moduleId ?? "analysis.runs",
      instanceId: res.instance?.instanceId ?? null,
    };
  }

  const adapters =
    deps.adapterRegistry ??
    getAnalysisSourceAdapterRegistryForApi(deps.api, undefined, deps.derivedRegistry);

  let moduleId: AnalyzeModuleId;
  if (input.moduleId) {
    moduleId = input.moduleId;
  } else {
    let capabilities: AnalysisSourceCapabilities | null = null;
    try {
      capabilities = await adapters.inspectCapabilities(normalizedSource);
    } catch {
      capabilities = null;
    }
    moduleId = resolveDefaultModuleForSource(normalizedSource, capabilities);
  }

  if (!isTargetStillCurrent()) {
    return {
      source: normalizedSource,
      moduleId,
      cancelled: true,
    };
  }

  const registered = workspace.registerSource(normalizedSource, { select: true });

  store.applyOpenTarget({
    source: registered,
    moduleId,
    ...(input.derivedDatasetId !== undefined
      ? { derivedDatasetId: input.derivedDatasetId }
      : {}),
    ...(input.parametricCubeDatasetId !== undefined
      ? { parametricCubeDatasetId: input.parametricCubeDatasetId }
      : {}),
    ...(input.focus !== undefined ? { focus: input.focus } : {}),
    ...(input.viewSurface !== undefined ? { viewSurface: input.viewSurface } : {}),
    ...(input.splitMode !== undefined ? { splitMode: input.splitMode } : {}),
    ...(input.rightToolId !== undefined ? { rightToolId: input.rightToolId } : {}),
    ...(input.activeResultFieldRef !== undefined
      ? { activeResultFieldRef: input.activeResultFieldRef }
      : {}),
    ...(input.availableSpatialQuantities !== undefined
      ? { availableSpatialQuantities: input.availableSpatialQuantities }
      : {}),
    ...(input.spatialOverlay !== undefined ? { spatialOverlay: input.spatialOverlay } : {}),
    ...(input.textureSelection !== undefined ? { textureSelection: input.textureSelection } : {}),
  });

  activateAnalyzeSurface(deps.layout);

  const outcome: OpenAnalyzeForSourceOutcome = {
    source: registered,
    moduleId,
  };
  deps.onOpened?.(outcome);
  return outcome;
}

function buildContextDeps(
  deps: OpenAnalyzeForSourceDeps,
  context: CommandContext,
): OpenAnalyzeForSourceDeps {
  return {
    ...deps,
    ...(context.analysisContext ? { analysisContext: deps.analysisContext ?? context.analysisContext } : {}),
    ...(context.analyzeWorkspace
      ? { analyzeWorkspace: deps.analyzeWorkspace ?? context.analyzeWorkspace }
      : {}),
    ...(context.derivedDatasets ? { derivedRegistry: deps.derivedRegistry ?? context.derivedDatasets } : {}),
    ...(context.api ? { api: deps.api ?? context.api } : {}),
    ...(context.layout ? { layout: deps.layout ?? context.layout } : {}),
    shouldApply: () => {
      if (context.signal?.aborted) return false;
      if (deps.shouldApply && !deps.shouldApply()) return false;
      return true;
    },
  };
}

export function createAnalyzeOpenIntentCommands(
  deps: OpenAnalyzeForSourceDeps = {},
): readonly CommandContribution[] {
  return [
    {
      id: ANALYZE_OPEN_SOURCE_COMMAND_ID,
      title: "Open in Analyze",
      group: "analysis",
      category: "Analysis",
      scope: "global",
      requiresInput: true,
      isEnabled: (context) => {
        const input = context.input as Partial<OpenAnalyzeSourceInput> | undefined;
        return Boolean(input && isValidAnalysisSource(input.source));
      },
      disabledReason: (context) => {
        const input = context.input as Partial<OpenAnalyzeSourceInput> | undefined;
        return input && isValidAnalysisSource(input.source)
          ? null
          : "Provide a valid AnalysisSource to open in Analyze Studio.";
      },
      run: async (context): Promise<CommandResult> => {
        const input = context.input as Partial<OpenAnalyzeSourceInput> | undefined;
        if (!input || !isValidAnalysisSource(input.source)) {
          return {
            status: "failed",
            commandId: ANALYZE_OPEN_SOURCE_COMMAND_ID,
            message: "Provide a valid AnalysisSource to open in Analyze Studio.",
          };
        }
        const outcome = await openAnalyzeSource(
          input as OpenAnalyzeSourceInput,
          buildContextDeps(deps, context),
        );
        if (outcome.cancelled) {
          return {
            status: "cancelled",
            commandId: ANALYZE_OPEN_SOURCE_COMMAND_ID,
            message: "Cancelled source inspection because the active workspace changed.",
          };
        }
        return {
          status: "completed",
          commandId: ANALYZE_OPEN_SOURCE_COMMAND_ID,
          message: `Opened data source ${outcome.source.label} in Analyze Studio.`,
        };
      },
    },
    {
      id: ANALYZE_CREATE_DRAFT_INSTANCE_COMMAND_ID,
      title: "Add Analysis Draft",
      group: "analysis",
      category: "Analysis",
      scope: "global",
      requiresInput: true,
      isEnabled: (context) => {
        const input = context.input as Partial<CreateDraftInstanceIntentInput> | undefined;
        return Boolean(input && typeof input.moduleId === "string" && input.moduleId.startsWith("analysis."));
      },
      disabledReason: (context) => {
        const input = context.input as Partial<CreateDraftInstanceIntentInput> | undefined;
        return input && typeof input.moduleId === "string" && input.moduleId.startsWith("analysis.")
          ? null
          : "Provide a valid moduleId to create an analysis draft.";
      },
      run: (context): CommandResult => {
        const input = context.input as Partial<CreateDraftInstanceIntentInput> | undefined;
        if (!input || typeof input.moduleId !== "string") {
          return {
            status: "failed",
            commandId: ANALYZE_CREATE_DRAFT_INSTANCE_COMMAND_ID,
            message: "Provide a valid moduleId to create an analysis draft.",
          };
        }
        const outcome = createAnalyzeDraftInstance(
          input as CreateDraftInstanceIntentInput,
          buildContextDeps(deps, context),
        );
        return {
          status: "completed",
          commandId: ANALYZE_CREATE_DRAFT_INSTANCE_COMMAND_ID,
          message: `Created draft "${outcome.instance.label}".`,
        };
      },
    },
    {
      id: ANALYZE_OPEN_SAVED_ANALYSIS_COMMAND_ID,
      title: "Open Saved Analysis",
      group: "analysis",
      category: "Analysis",
      scope: "global",
      requiresInput: true,
      isEnabled: (context) => {
        const input = context.input as Partial<OpenSavedAnalysisIntentInput> | undefined;
        return Boolean(input && typeof input.instanceId === "string" && input.instanceId.trim().length > 0);
      },
      disabledReason: (context) => {
        const input = context.input as Partial<OpenSavedAnalysisIntentInput> | undefined;
        return input && typeof input.instanceId === "string" && input.instanceId.trim().length > 0
          ? null
          : "Provide a saved analysis instanceId.";
      },
      run: (context): CommandResult => {
        const input = context.input as Partial<OpenSavedAnalysisIntentInput> | undefined;
        if (!input || typeof input.instanceId !== "string") {
          return {
            status: "failed",
            commandId: ANALYZE_OPEN_SAVED_ANALYSIS_COMMAND_ID,
            message: "Provide a saved analysis instanceId.",
          };
        }
        const outcome = openSavedAnalysis(
          input as OpenSavedAnalysisIntentInput,
          buildContextDeps(deps, context),
        );
        if (outcome.missingInstance) {
          return {
            status: "failed",
            commandId: ANALYZE_OPEN_SAVED_ANALYSIS_COMMAND_ID,
            message: `Saved analysis "${input.instanceId}" was not found.`,
          };
        }
        return {
          status: "completed",
          commandId: ANALYZE_OPEN_SAVED_ANALYSIS_COMMAND_ID,
          message: `Opened saved analysis "${outcome.instance?.label ?? input.instanceId}".`,
        };
      },
    },
    {
      id: ANALYZE_OPEN_RESULT_COMMAND_ID,
      title: "Open Result in Analyze",
      group: "analysis",
      category: "Analysis",
      scope: "global",
      requiresInput: true,
      isEnabled: (context) => {
        const input = context.input as Partial<OpenAnalyzeResultIntentInput> | undefined;
        return Boolean(
          input &&
            isValidAnalysisSource(input.source) &&
            typeof input.resultId === "string" &&
            input.resultId.trim().length > 0,
        );
      },
      disabledReason: (context) => {
        const input = context.input as Partial<OpenAnalyzeResultIntentInput> | undefined;
        return input &&
          isValidAnalysisSource(input.source) &&
          typeof input.resultId === "string" &&
          input.resultId.trim().length > 0
          ? null
          : "Provide a source and exact resultId to open.";
      },
      run: (context): CommandResult => {
        const input = context.input as Partial<OpenAnalyzeResultIntentInput> | undefined;
        if (!input || !isValidAnalysisSource(input.source) || typeof input.resultId !== "string") {
          return {
            status: "failed",
            commandId: ANALYZE_OPEN_RESULT_COMMAND_ID,
            message: "Provide a source and exact resultId to open.",
          };
        }
        const outcome = openAnalyzeResult(
          input as OpenAnalyzeResultIntentInput,
          buildContextDeps(deps, context),
        );
        if (outcome.missingArtifact) {
          return {
            status: "failed",
            commandId: ANALYZE_OPEN_RESULT_COMMAND_ID,
            message: `Result "${input.resultId}" is unavailable.`,
          };
        }
        return {
          status: "completed",
          commandId: ANALYZE_OPEN_RESULT_COMMAND_ID,
          message: `Opened result "${input.resultId}".`,
        };
      },
    },
    {
      id: ANALYZE_INSTANTIATE_TEMPLATE_COMMAND_ID,
      title: "Add Analysis From Template",
      group: "analysis",
      category: "Analysis",
      scope: "global",
      requiresInput: true,
      isEnabled: (context) => {
        const input = context.input as Partial<InstantiateTemplateIntentInput> | undefined;
        return Boolean(input && (input.template || (typeof input.templateId === "string" && input.templateId.trim().length > 0)));
      },
      disabledReason: (context) => {
        const input = context.input as Partial<InstantiateTemplateIntentInput> | undefined;
        return input && (input.template || (typeof input.templateId === "string" && input.templateId.trim().length > 0))
          ? null
          : "Select an analysis template to instantiate.";
      },
      run: (context): CommandResult => {
        const input = context.input as Partial<InstantiateTemplateIntentInput> | undefined;
        if (!input) {
          return {
            status: "failed",
            commandId: ANALYZE_INSTANTIATE_TEMPLATE_COMMAND_ID,
            message: "Select an analysis template to instantiate.",
          };
        }
        const outcome = instantiateAnalyzeTemplate(
          input as InstantiateTemplateIntentInput,
          buildContextDeps(deps, context),
        );
        if (!outcome.ok) {
          return {
            status: "failed",
            commandId: ANALYZE_INSTANTIATE_TEMPLATE_COMMAND_ID,
            message: outcome.error ?? "Failed to instantiate template.",
          };
        }
        return {
          status: "completed",
          commandId: ANALYZE_INSTANTIATE_TEMPLATE_COMMAND_ID,
          message: `Created ${outcome.instanceIds?.length ?? 0} draft analyses from template.`,
        };
      },
    },
  ];
}

export function createSaveAnalyzeWorkspaceCommand(
  deps: OpenAnalyzeForSourceDeps = {},
): CommandContribution {
  return {
    id: ANALYZE_SAVE_WORKSPACE_COMMAND_ID,
    title: "Save Analyze Workspace",
    shortTitle: "Save Workspace",
    group: "analysis",
    category: "Analysis",
    scope: "workspace",
    isEnabled: () => true,
    run: async (context: CommandContext): Promise<CommandResult> => {
      const inputRec =
        context.input && typeof context.input === "object"
          ? (context.input as { folderPath?: string | null })
          : undefined;
      const outcome = await saveAnalyzeWorkspace({
        ...buildContextDeps(deps, context),
        ...(inputRec?.folderPath !== undefined ? { folderPath: inputRec.folderPath } : {}),
      });
      if (!outcome.ok) {
        return {
          status: "failed",
          commandId: ANALYZE_SAVE_WORKSPACE_COMMAND_ID,
          message: outcome.error ?? "Failed to save analysis workspace.",
        };
      }
      return {
        status: "completed",
        commandId: ANALYZE_SAVE_WORKSPACE_COMMAND_ID,
        message:
          outcome.scope === "folder-sidecar"
            ? `Saved analysis workspace sidecar (r${outcome.revision ?? 1}).`
            : `Saved analysis workspace to scene (r${outcome.revision ?? 1}).`,
      };
    },
  };
}

export function createOpenAnalyzeForSourceCommand(
  deps: OpenAnalyzeForSourceDeps = {},
): CommandContribution {
  return {
    id: OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
    title: "Open in Analyze Studio",
    group: "analysis",
    category: "Analysis",
    scope: "global",
    requiresInput: true,
    isEnabled: (context: CommandContext) => parseOpenAnalyzeInput(context.input) !== null,
    disabledReason: (context: CommandContext) =>
      parseOpenAnalyzeInput(context.input)
        ? null
        : "Provide a valid AnalysisSource to open in Analyze Studio.",
    run: async (context: CommandContext): Promise<CommandResult> => {
      const parsed = parseOpenAnalyzeInput(context.input);
      if (!parsed) {
        return {
          status: "failed",
          commandId: OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
          message: "Provide a valid AnalysisSource to open in Analyze Studio.",
        };
      }
      const outcome = await openAnalyzeForSource(parsed, buildContextDeps(deps, context));
      if (outcome.cancelled) {
        return {
          status: "cancelled",
          commandId: OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
          message: "Cancelled opening Analyze Studio because the active session changed.",
        };
      }
      return {
        status: "completed",
        commandId: OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
        message: `Opened ${outcome.source.label} in ${outcome.moduleId}.`,
      };
    },
  };
}
