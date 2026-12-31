import type { ComponentType } from "react";
import type { LucideIcon } from "lucide-react";

import type { StudyStageResult } from "@/kernel/api/apiTypes";
import type { CommandContribution } from "@/kernel/commands/commandTypes";
import type { ModeScalarRepresentation } from "@/shared/domain/analysis/modeDiagnostics";
import type { PhasorConvention } from "@/shared/domain/analysis/phasorConventionAdapter";
import type { TextureOverlaySpec } from "@/shared/domain/analysis/textureOverlay";
import type {
  TrajectoryFormat,
  TrajectoryModeSlice2D,
  TrajectoryModeVolume3D,
  TrajectoryPipelineSpec,
  TrajectoryPostprocessResult,
  TrajectoryPostprocessingClient,
  TrajectoryPostprocessingClientOptions,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import type { Viewport3DQualityProfileId } from "@/shared/viewport3dQualityLabels";

export type CoreAnalyzeModuleId =
  | "analysis.runs"
  | "analysis.dispersion"
  | "analysis.resonance"
  | "analysis.eigensolve"
  | "analysis.hysteresis"
  | "analysis.time-tables"
  | "analysis.magnetic-textures";

export type AnalyzeModuleId = CoreAnalyzeModuleId | `analysis.${string}`;

export type AnalyzeViewSurface = "charts" | "analyze-2d" | "analyze-3d";
export type AnalyzeSplitMode = "solo" | "split-2d" | "split-3d" | "compare-ab";

export interface ActiveStudyAnalysisSource {
  readonly kind: "active-study";
  readonly id: string;
  readonly sessionId: string;
  readonly runId: string;
  readonly stageId?: string;
  /** Authoritative location from the session-scoped run descriptor. */
  readonly artifactDirectory?: string;
  readonly status: "running" | "partial" | "completed" | "failed";
  readonly label: string;
  readonly discretization?: "fdm" | "fem";
}

export interface SavedRunAnalysisSource {
  /** Single saved project run, stage result, or standalone simulation folder (FEM or FDM). */
  readonly kind: "saved-run";
  readonly id: string;
  readonly runId: string;
  readonly projectId?: string;
  /** Optional live session ID that produced this run (used to isolate session tabs). */
  readonly sessionId?: string;
  /** Optional human-readable problem/session name for disambiguation across sessions. */
  readonly sessionName?: string;
  /** Optional backend API base URL owning this saved project run. */
  readonly apiBaseUrl?: string;
  /** Canonical absolute simulation folder path for sessionless loading. */
  readonly folderPath?: string;
  /** Workspace DB item ID for `workspace.open-results-folder`. */
  readonly workspaceItemId?: string;
  /** Stage result artifact ID for `openStudyResult` ("Preview last saved result"). */
  readonly stageResultId?: string;
  /** Full canonical saved Study stage result identity (`step_id`, `case_id`, `attempt_id`, digests). */
  readonly studyStageResult?: StudyStageResult;
  readonly label: string;
  readonly discretization?: "fdm" | "fem";
  readonly completedAt?: string;
}

export interface FolderSweepParameterSpec {
  readonly name: string;
  readonly unit: string;
  readonly values: readonly (number | string)[];
}

export interface FolderBatchAnalysisSource {
  /** Multi-simulation directory, parametric sweep folder, or project batch. */
  readonly kind: "folder-batch";
  readonly id: string;
  readonly rootPath: string;
  readonly workspaceItemId?: string;
  readonly projectBatchId?: string;
  readonly label: string;
  readonly memberPaths: readonly string[];
  readonly sweepParameter?: FolderSweepParameterSpec;
  readonly discoveryRevision: number;
}

export interface StandaloneFileAnalysisSource {
  /** Single `.zarr` (v2/v3), `.zarr.zip`, or `.h5`/`.hdf5` trajectory file. */
  readonly kind: "standalone-file";
  readonly id: string;
  readonly path: string;
  readonly format: TrajectoryFormat;
  readonly arrayName?: string;
  readonly label: string;
}

export type AnalysisSource =
  | ActiveStudyAnalysisSource
  | SavedRunAnalysisSource
  | FolderBatchAnalysisSource
  | StandaloneFileAnalysisSource;

export type AnalysisDatasetKind =
  | "dispersion_1d"
  | "dispersion_2d_ifc"
  | "dsf_1d"
  | "dsf_3d"
  | "fmr_spectrum"
  | "fft_spatial_mode"
  | "fmr_field_map"
  | "eigen_spectrum"
  | "hysteresis_loop"
  | "saved_scalar_trace"
  | "time_trajectory"
  | "stft_spectrogram"
  | "core_trajectory"
  | "folder_sweep_map"
  | "folder_overlay_bundle"
  | "parametric_cube";

export interface AnalysisSourceCapabilities {
  readonly discretization: "fdm" | "fem" | "mixed" | "trajectory";
  readonly availableDatasets: readonly AnalysisDatasetKind[];
  readonly supportedModules: readonly AnalyzeModuleId[];
  readonly supportsSpatial2D: boolean;
  readonly supportsSpatial3D: boolean;
  readonly supportsComparison: boolean;
  readonly isPartial: boolean;
  readonly hasMaterialParamsForAnalytic: boolean;
}

export interface AnalysisDatasetDescriptor {
  readonly datasetId: string;
  readonly sourceId: string;
  readonly kind: AnalysisDatasetKind;
  readonly label: string;
  readonly stageId?: string;
  readonly revision: string;
  readonly isDerived: boolean;
  readonly derivedDatasetId?: string;
  readonly provenance?: Readonly<Record<string, string | number | boolean>>;
}

export interface AnalysisSourceAdapter<TSource extends AnalysisSource = AnalysisSource> {
  readonly kind: TSource["kind"];
  inspectCapabilities(source: TSource, signal?: AbortSignal): Promise<AnalysisSourceCapabilities>;
  listDatasets(source: TSource, signal?: AbortSignal): Promise<readonly AnalysisDatasetDescriptor[]>;
  dispose?(sourceId: string): void;
}

export type ActiveResultFieldSourceKind =
  | "eigen-mode"
  | "frequency-response"
  | "trajectory-mode-slice"
  | "hysteresis-step"
  | "saved-field";

export type ActiveResultFieldPlane = "xy" | "xz" | "yz";

export interface ActiveResultFieldRef {
  readonly id: string;
  readonly sourceId: string;
  readonly sourceKind: ActiveResultFieldSourceKind;
  readonly discretization: "fdm" | "fem" | "trajectory";
  readonly label: string;
  readonly runId?: string;
  readonly generationId?: string;
  readonly projectId?: string;
  readonly folderPath?: string;
  readonly stageId?: string;
  readonly datasetId?: string;
  readonly datasetRevision?: string;
  readonly quantityId?: string;
  readonly fieldId?: string;
  readonly fieldQuantityId?: string;
  readonly fieldResourceKey?: string;
  readonly fieldRevision?: string;
  readonly meshIdentity?: string | null;
  readonly sampleIndex?: number;
  readonly modeIndex?: number;
  readonly modeId?: string;
  readonly frequencyIndex?: number;
  readonly pointId?: number | string;
  readonly snapshotId?: string;
  readonly frameIndex?: number;
  readonly frequencyHz?: number;
  readonly fieldValueT?: number;
  readonly kVectorRadPerM?: readonly [number, number, number];
  /** Complex phase rotation relative to the selected Fourier amplitude (radians). */
  readonly phaseAlignmentRad?: number;
  /** Optional formatted wavevector label (e.g. `k_x = 12.5 rad/μm` or `FT k_x* = −23.0 rad/μm`). */
  readonly wavevectorLabel?: string;
  /** Whether `kVectorRadPerM` comes from an exact Bloch solve or a spatial Fourier peak of a `k = 0` mode. */
  readonly kProvenance?: "bloch" | "fourier-peak";
  /** Optional managed payload lease ID inside `DerivedPayloadCache` (heavy buffers live out of React state). */
  readonly payloadLeaseId?: string;
  /** Canonical saved `StudyStageResult` identity when previewing a published stage final state. */
  readonly studyStageResult?: StudyStageResult;
  /** Optional inline lightweight 2D trajectory mode slice metadata/preview. */
  readonly modeSlice2D?: TrajectoryModeSlice2D;
  /** Optional inline full 3D complex vector mode volume from time-domain FFT extraction. */
  readonly modeVolume3D?: TrajectoryModeVolume3D;
  readonly representation: ModeScalarRepresentation;
  readonly component?: "transverse_1" | "transverse_2" | "x" | "y" | "z" | "dominant";
  readonly showNodes: boolean;
  readonly showArrows: boolean;
  readonly plane: ActiveResultFieldPlane;
  readonly sliceFraction: number;
  readonly phasorConvention?: PhasorConvention;
}

export interface AnalysisFocus {
  readonly stageId?: string;
  readonly datasetId?: string;
  readonly datasetRevision?: string;
  readonly parametricCubeDatasetId?: string | null;
  readonly branchId?: string;
  readonly modeId?: string;
  readonly sampleIndex?: number;
  readonly frequencyHz?: number;
  readonly fieldValueT?: number;
  readonly pointIndex?: number;
  readonly kRadPerM?: readonly [number, number];
  readonly roiBox?: readonly [number, number, number, number] | null;
  readonly timeWindowS?: readonly [number, number] | null;
  readonly timeWindowSeriesId?: string;
}

export type AnalyzeSpatialSurfaceStyle3D = "surface" | "surface+edges" | "wireframe";
export type AnalyzeSpatialRenderMode3D = "scientific" | "presentation";
export type AnalyzeSpatialPlanarQuality = "interactive" | "export";
export type AnalyzeSpatialVectorLengthMode = "magnitude" | "uniform";
export type AnalyzeSpatialVectorColorMode = "orientation" | "monochrome" | "magnitude";
export type AnalyzeSpatialColorbarLayout = "docked-right" | "docked-bottom" | "floating";
export type AnalyzeSpatialColorbarCorner =
  | "top-right"
  | "top-left"
  | "bottom-right"
  | "bottom-left";

/**
 * Constrained spatial quantity descriptor advertised by the currently loaded
 * offline/analyze dataset (e.g. `m`, `b_ext`, `e_dens` at a given time step).
 */
export interface AnalyzeSpatialQuantityOption {
  readonly id: string;
  readonly label: string;
  readonly unit: string;
  readonly vector: boolean;
  /** Backing trajectory file path (when different from the primary trajectory). */
  readonly path?: string;
  /** Backing array name inside a `.zarr` / `.h5` store (e.g. `m_t`, `b_ext`, `e_dens`). */
  readonly arrayName?: string;
  readonly components: readonly {
    readonly value: string;
    readonly label: string;
    readonly outputKind?: "scalar" | "vector";
  }[];
}

/**
 * Shared per-Analyze-tab spatial visualization settings controlled by the modular
 * 2D/3D viewport inspectors and consumed by `SpatialModeViewerPane`.
 */
export interface AnalyzeSpatialVisualizationState {
  readonly selectedQuantityId: string | null;
  readonly component: "direction" | "x" | "y" | "z" | "magnitude";
  readonly colormap: string;
  readonly rangeMode: "auto" | "symmetric" | "manual";
  readonly rangeMin: number | null;
  readonly rangeMax: number | null;
  readonly rasterOpacity: number;
  readonly showColor: boolean;
  readonly showArrows: boolean;
  readonly showContours: boolean;
  readonly showStreamlines: boolean;
  readonly showMesh: boolean;
  readonly vectorBudget: number;
  readonly vectorScale: number;
  readonly vectorOpacity: number;
  readonly vectorThickness: number;
  readonly vectorLengthMode: AnalyzeSpatialVectorLengthMode;
  readonly vectorColorMode: AnalyzeSpatialVectorColorMode;
  readonly vectorMonochromeColor: string;
  readonly plane: ActiveResultFieldPlane;
  readonly sliceFraction: number;
  readonly planarQuality: AnalyzeSpatialPlanarQuality;
  readonly resolutionWidth: number;
  readonly resolutionHeight: number;
  readonly renderMode3D: AnalyzeSpatialRenderMode3D;
  readonly qualityProfile3D: Viewport3DQualityProfileId;
  readonly surfaceRenderStyle3D: AnalyzeSpatialSurfaceStyle3D;
  readonly clipEnabled: boolean;
  readonly clipAxis: "x" | "y" | "z";
  readonly clipPositionPercent: number;
  readonly clipFlipped: boolean;
  /** 3D transparency proportional to local mode amplitude (0 amplitude -> transparent). */
  readonly amplitudeAlpha3D: boolean;
  /** Toggle colorbar visibility in Analyze 2D / 3D mode visualization. */
  readonly colorbarVisible: boolean;
  /** Dock colorbar outside visualization (`docked-right`, `docked-bottom`) or overlay (`floating`). */
  readonly colorbarLayout: AnalyzeSpatialColorbarLayout;
  /** Corner anchor when `colorbarLayout === "floating"`. */
  readonly colorbarFloatingCorner: AnalyzeSpatialColorbarCorner;
}

export interface TextureSelectionState {
  readonly ownerKey: string;
  readonly resultId: string | null;
  readonly resultRevision: string | null;
  readonly plane: ActiveResultFieldPlane;
  readonly sliceCoordinateM: number | null;
  readonly frameIndex: number | null;
  readonly timeS: number | null;
  readonly selectedTrackIds: readonly string[];
  readonly focusedTrackId: string | null;
  readonly followMode: "follow_live" | "inspect_frame";
}

export interface AnalysisContextState {
  readonly activeSource: AnalysisSource | null;
  readonly pinnedCompareSources: readonly AnalysisSource[];
  readonly activeModuleId: AnalyzeModuleId;
  readonly viewSurface: AnalyzeViewSurface;
  readonly splitMode: AnalyzeSplitMode;
  readonly activeDerivedDatasetId: string | null;
  readonly parametricCubeDatasetId?: string | null;
  readonly activeResultFieldRef: ActiveResultFieldRef | null;
  readonly secondaryResultFieldRef: ActiveResultFieldRef | null;
  readonly focus: AnalysisFocus | null;
  readonly activeRightToolIdByModule: Readonly<Record<string, string>>;
  readonly availableSpatialQuantities: readonly AnalyzeSpatialQuantityOption[];
  readonly spatialVisualization: AnalyzeSpatialVisualizationState;
  /** Optional vector overlay spec (core trajectories, dynamic m_z=0 contours, rings) for `SpatialModeViewerPane`. */
  readonly spatialOverlay?: TextureOverlaySpec | null;
  /** Canonical texture selection & live/frame cursor owned by `analysis.magnetic-textures`. */
  readonly textureSelection?: TextureSelectionState | null;
  /** Decision 2B: auto-render explicitly badged ANALYTIC MODEL overlays when material params are known. */
  readonly analyticOverlayEnabled: boolean;
  /** Decision 2B / Review Focus #4: explicit non-blocking notice when user clicks an analytic-only point. */
  readonly analyticOnlyNotice: boolean;
  readonly analyticOnlyNoticeMessage: string | null;
}

export interface DerivedDatasetRecipeRef {
  readonly kind: "single-trajectory" | "folder-batch" | "analytical-model";
  readonly spec: TrajectoryPipelineSpec;
  readonly aggregationMode?: FolderBatchAggregationMode;
  readonly sweepParamName?: string;
  readonly sweepParamUnit?: string;
  readonly memberCount?: number;
  readonly analyticalModelId?: string;
  readonly analyticalQuantity?: string;
}

export interface DerivedDatasetParentRef {
  readonly kind:
    | "source_dataset"
    | "instance_output"
    | "analytical_model"
    | "imported_reference";
  readonly id: string;
  readonly outputId?: string;
  readonly revision: string;
  readonly role?: string;
}

export interface DerivedDatasetArtifactIntegrity {
  readonly path: string;
  readonly sha256?: string;
  readonly verifiedAtIso?: string;
}

export interface DerivedDataset {
  /** Deterministic identifier `"derived:<cacheKey>"`. */
  readonly id: string;
  /** Optional workspace/backend owner key isolating derived datasets across workspaces. */
  readonly ownerKey?: string;
  /** SHA-256 key from backend or deterministic batch recipe hash. */
  readonly cacheKey: string;
  readonly label: string;
  readonly parentSourceId: string;
  readonly parentSourceKind: AnalysisSource["kind"];
  /** Producer analysis or analytical model instance ID (Spec 36 §5/§8). */
  readonly producerInstanceId?: string;
  /** Logical output channel produced by `producerInstanceId` (e.g. `"spectrum"`, `"peaks"`). */
  readonly outputId?: string;
  /** Monotonic output revision for this `(producerInstanceId, outputId)` pair. */
  readonly outputRevision?: number;
  /** Full multi-parent provenance list (sources, parent instance outputs, models, imports). */
  readonly parentInputs?: readonly DerivedDatasetParentRef[];
  readonly datasetKind: AnalysisDatasetKind;
  readonly compatibleModules: readonly AnalyzeModuleId[];
  readonly recipe: DerivedDatasetRecipeRef;
  readonly hasSpatialModeSlice: boolean;
  readonly persistedArtifactPath?: string;
  readonly persistedArtifactIntegrity?: DerivedDatasetArtifactIntegrity;
  readonly createdAtIso: string;
  /** True when generated by a local synthetic fallback preview rather than real simulation data. */
  readonly isSynthetic?: boolean;
  /** Lease reference into the byte-budgeted LRU `DerivedPayloadCache` (never stored in React state). */
  readonly payloadLeaseId: string;
}

export type AnalysisPersistenceScope = "live-scene" | "folder-sidecar" | "workspace-local";

export type SavedAnalysisRecordKind =
  | "postprocess-recipe"
  | "pinned-view"
  | "reference-overlay";

export interface SavedAnalysisRecord {
  readonly recordId: string;
  readonly kind: SavedAnalysisRecordKind;
  readonly sourceId: string;
  readonly moduleId: AnalyzeModuleId;
  readonly label: string;
  readonly schemaVersion: string;
  readonly payload: Readonly<Record<string, unknown>>;
  readonly updatedAtIso: string;
}

export interface AnalysisPersistenceAdapter {
  readonly scope: AnalysisPersistenceScope;
  listRecords(source: AnalysisSource, signal?: AbortSignal): Promise<readonly SavedAnalysisRecord[]>;
  saveRecord(source: AnalysisSource, record: SavedAnalysisRecord): Promise<SavedAnalysisRecord>;
  deleteRecord(source: AnalysisSource, recordId: string): Promise<void>;
}

export interface AnalyzeModulePanelProps {
  readonly moduleId: AnalyzeModuleId;
  /** Active Analyze Tree instance ID when hosted inside Modular Analyze Studio (Spec 36). */
  readonly instanceId?: string;
  /** Active Analyze Tree standalone AnalyticalModelInstance ID when hosted in Modular Analyze Studio. */
  readonly modelInstanceId?: string;
}

export interface AnalyzeModuleWorkspaceProps {
  readonly moduleId: AnalyzeModuleId;
  readonly viewSurface: AnalyzeViewSurface;
  readonly splitMode: AnalyzeSplitMode;
  /** Active Analyze Tree instance ID when hosted inside Modular Analyze Studio (Spec 36). */
  readonly instanceId?: string;
  /** Active Analyze Tree standalone AnalyticalModelInstance ID when hosted in Modular Analyze Studio. */
  readonly modelInstanceId?: string;
}

export interface AnalyzeRightToolPanelDescriptor {
  readonly id: string;
  readonly label: string;
  readonly icon: LucideIcon;
  readonly Component: ComponentType<AnalyzeModulePanelProps>;
  readonly availableWhen?: (ctx: {
    readonly source: AnalysisSource | null;
    readonly datasetKinds: readonly AnalysisDatasetKind[];
  }) => boolean;
}

export interface AnalyzeSpatialCapabilities {
  readonly supports2D: boolean;
  readonly supports3D: boolean;
  readonly supportsCompareAB: boolean;
  readonly supportsRoiBrushing: boolean;
  readonly defaultSplitMode: AnalyzeSplitMode;
}

export interface AnalyzeModulePlugin {
  readonly id: AnalyzeModuleId;
  readonly label: string;
  readonly icon: LucideIcon;
  readonly order: number;
  readonly acceptsSources: readonly AnalysisSource["kind"][];
  readonly acceptsDatasetKinds: readonly AnalysisDatasetKind[];
  readonly supportsBatchFolder: boolean;
  readonly LeftPanel: ComponentType<AnalyzeModulePanelProps>;
  readonly CenterWorkspace: ComponentType<AnalyzeModuleWorkspaceProps>;
  readonly RightToolPanels: readonly AnalyzeRightToolPanelDescriptor[];
  /** Side-effect-only synchronization that must remain mounted across Analyze layout changes. */
  readonly SyncController?: ComponentType;
  readonly spatialCapabilities: AnalyzeSpatialCapabilities;
  readonly commands: readonly CommandContribution[];
}

export interface AnalyzeModuleManifest {
  readonly id: AnalyzeModuleId;
  readonly label: string;
  readonly icon: LucideIcon;
  readonly order: number;
  /** `true` for the 6 built-in core modules; `false` for optional modules in the `+` slot. */
  readonly core: boolean;
  readonly acceptsSources: readonly AnalysisSource["kind"][];
  readonly acceptsDatasetKinds: readonly AnalysisDatasetKind[];
  readonly supportsBatchFolder: boolean;
  readonly spatialCapabilities: AnalyzeSpatialCapabilities;
  readonly load: () => Promise<{ readonly default: AnalyzeModulePlugin }>;
}

export type AnalyzeOpenIntentKind =
  | "open-source"
  | "create-draft"
  | "open-saved"
  | "open-result"
  | "instantiate-template";

export interface OpenAnalyzeForSourceInput {
  readonly source: AnalysisSource;
  readonly moduleId?: AnalyzeModuleId;
  readonly openIntent?: AnalyzeOpenIntentKind;
  readonly instanceId?: string;
  readonly viewId?: string;
  readonly resultId?: string;
  readonly datasetRevision?: string;
  readonly templateId?: string;
  readonly derivedDatasetId?: string;
  readonly parametricCubeDatasetId?: string | null;
  readonly focus?: AnalysisFocus;
  readonly viewSurface?: AnalyzeViewSurface;
  readonly splitMode?: AnalyzeSplitMode;
  readonly rightToolId?: string;
  /** Optional pre-published spatial field ref (e.g. saved `StudyStageResult` 3D preview). */
  readonly activeResultFieldRef?: ActiveResultFieldRef | null;
  /** Optional constrained spatial quantity catalog for the opened field. */
  readonly availableSpatialQuantities?: readonly AnalyzeSpatialQuantityOption[];
  /** Optional initial texture spatial overlay & selection when opening `analysis.magnetic-textures`. */
  readonly spatialOverlay?: TextureOverlaySpec | null;
  readonly textureSelection?: TextureSelectionState | null;
}

export type FolderBatchAggregationMode = "sweep-map" | "curve-overlay";

export interface FolderBatchProgress {
  readonly total: number;
  readonly completed: number;
  readonly failed: number;
  readonly cachedHits: number;
  readonly activePaths: readonly string[];
  readonly cancelled: boolean;
}

export interface FolderBatchMemberFailure {
  readonly path: string;
  readonly name: string;
  readonly paramValue?: number | string | null;
  readonly error: string;
  readonly status?: number;
}

export interface FolderBatchCompletedMember {
  readonly index: number;
  readonly path: string;
  readonly name: string;
  readonly paramValue?: number | string | null;
  readonly result: TrajectoryPostprocessResult;
}

export interface FolderBatchSweepMapPayload {
  readonly kind: "folder_sweep_map";
  readonly sweepParamName: string;
  readonly sweepParamUnit: string;
  readonly paramValues: readonly (number | string)[];
  readonly memberPaths: readonly string[];
  readonly frequenciesHz: readonly number[];
  /** Row-major `[nCompleted, nFreq]` intensity matrix `P(param, f)` (`NaN` outside a row's frequency support). */
  readonly values: Float64Array;
  readonly shape: readonly [number, number];
  readonly peakFrequenciesHz: readonly (number | null)[];
  /** Per-row valid frequency support `[fMinHz, fMaxHz]` prior to grid alignment. */
  readonly supportBoundsHz?: readonly (readonly [number, number])[];
  /** True only when explicitly produced from synthetic preview rows. */
  readonly isSynthetic?: boolean;
}

export interface FolderBatchOverlaySeries {
  readonly path: string;
  readonly label: string;
  readonly paramValue?: number | string | null;
  readonly frequenciesHz: readonly number[];
  readonly psd: readonly number[];
  readonly chiReal: readonly number[];
  readonly chiImag: readonly number[];
  readonly cached: boolean;
  readonly cacheKey: string;
  readonly isSynthetic?: boolean;
}

export interface FolderBatchOverlayBundlePayload {
  readonly kind: "folder_overlay_bundle";
  readonly sweepParamName: string;
  readonly sweepParamUnit: string;
  readonly series: readonly FolderBatchOverlaySeries[];
  readonly isSynthetic?: boolean;
}

export interface FolderBatchRunOptions {
  readonly aggregationMode: FolderBatchAggregationMode;
  readonly concurrency?: number;
  readonly signal?: AbortSignal;
  readonly onProgress?: (progress: FolderBatchProgress) => void;
  readonly client?: TrajectoryPostprocessingClient;
  readonly clientOptions?: TrajectoryPostprocessingClientOptions;
  readonly persistence?: AnalysisPersistenceAdapter;
  readonly label?: string;
  readonly sweepParamName?: string;
  readonly sweepParamUnit?: string;
  /**
   * Optional ownership guard evaluated directly before registering derived datasets
   * or persisting batch recipes so superseded sessions/operations never pollute
   * the registry or evict newer session payloads from the LRU cache.
   */
  readonly shouldCommitResult?: () => boolean;
}

export interface FolderBatchRunResult {
  readonly derivedDataset: DerivedDataset;
  /** False when `shouldCommitResult` rejected registration to protect a newer owner. */
  readonly committed?: boolean;
  readonly sweepMap?: FolderBatchSweepMapPayload;
  readonly overlayBundle?: FolderBatchOverlayBundlePayload;
  readonly completedRows: readonly FolderBatchCompletedMember[];
  readonly failures: readonly FolderBatchMemberFailure[];
  readonly cachedHits: number;
  readonly total: number;
  readonly cancelled: boolean;
  readonly batchPythonScript: string;
}
