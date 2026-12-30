import type { StudyStageResult } from "@/kernel/api/apiTypes";

import type {
  AnalysisDatasetDescriptor,
  AnalysisDatasetKind,
  AnalysisSource,
  AnalysisSourceCapabilities,
  AnalyzeModuleId,
} from "../analysisContextTypes";

/**
 * Physical output quantity kinds declared by Analytical Model Library manifests
 * and consumed by compatible Analyze modules (`Outputs <-> Accepted Reference Quantities`).
 */
export type AnalyticalQuantityKind =
  | "f_of_H"
  | "f_of_k"
  | "f_of_kx_ky"
  | "delta_f_of_f"
  | "f0_scalar"
  | "core_orbit_xy_t"
  | "chi_of_f"
  | "v_g_of_k"
  | "ellipticity_of_H";

export type AnalyzeCatalogCategory =
  | "time-domain"
  | "spectroscopy"
  | "spin-waves"
  | "eigenmodes"
  | "magnetic-textures"
  | "quasi-static"
  | "magnetic-imaging"
  | "analytical-models"
  | "comparisons";

export type AnalyzeModuleInputContract =
  | "none"
  | "single-source"
  | "multi-input"
  | "parent-output";

export type TargetDiscretizationKind =
  | "fdm"
  | "fdm_multilayer"
  | "fem_nodal"
  | "sample_only";

export type TargetCoordinateFrame = "world_cartesian_m" | "object_local_m";

export type TargetWeightRule =
  | "auto"
  | "fdm_uniform_active_mask"
  | "fem_p1_lumped_volume_clipped"
  | "uniform_all_recorded_samples";

export interface PhysicalRoiBoxM {
  readonly minM: readonly [number, number, number];
  readonly maxM: readonly [number, number, number];
  readonly coordinateFrame?: TargetCoordinateFrame;
  readonly referenceObjectId?: string;
}

export type AnalysisTargetScope =
  | {
      readonly kind: "entire_domain" | "entire_magnetic_domain";
      readonly physicalRoiM?: PhysicalRoiBoxM | null;
      readonly coordinateFrame?: TargetCoordinateFrame;
      readonly topologyFingerprint?: string;
      readonly weightRule?: TargetWeightRule;
    }
  | {
      readonly kind: "all_recorded_samples";
      readonly weightRule?: TargetWeightRule;
    }
  | {
      readonly kind: "ferromagnet";
      readonly objectId: string;
      readonly objectLabel?: string;
      readonly layerId?: string;
      readonly physicalRoiM?: PhysicalRoiBoxM | null;
      readonly coordinateFrame?: TargetCoordinateFrame;
      readonly topologyFingerprint?: string;
      readonly weightRule?: TargetWeightRule;
    }
  | {
      readonly kind: "region";
      readonly regionId: string;
      readonly regionLabel?: string;
      readonly objectId?: string;
      readonly layerId?: string;
      readonly physicalRoiM?: PhysicalRoiBoxM | null;
      readonly coordinateFrame?: TargetCoordinateFrame;
      readonly topologyFingerprint?: string;
      readonly weightRule?: TargetWeightRule;
    }
  | {
      readonly kind: "spatial_roi";
      readonly roiBox: readonly [number, number, number, number];
      readonly zRange?: readonly [number, number] | null;
      readonly topologyFingerprint?: string;
      readonly weightRule?: TargetWeightRule;
    }
  | {
      readonly kind: "physical_box";
      readonly minM: readonly [number, number, number];
      readonly maxM: readonly [number, number, number];
      readonly coordinateFrame?: TargetCoordinateFrame;
      readonly referenceObjectId?: string;
      readonly topologyFingerprint?: string;
      readonly weightRule?: TargetWeightRule;
    }
  | {
      readonly kind: "custom_selection";
      readonly objectId?: string;
      readonly regionId?: string;
      readonly layerId?: string;
      readonly roiBox?: readonly [number, number, number, number] | null;
      readonly zRange?: readonly [number, number] | null;
      readonly minM?: readonly [number, number, number] | null;
      readonly maxM?: readonly [number, number, number] | null;
      readonly physicalRoiM?: PhysicalRoiBoxM | null;
      readonly coordinateFrame?: TargetCoordinateFrame;
      readonly referenceObjectId?: string;
      readonly nodeIndices?: readonly number[];
      readonly customIndices?: readonly number[];
      readonly topologyFingerprint?: string;
      readonly weightRule?: TargetWeightRule;
    };

export const ENTIRE_DOMAIN_TARGET_SCOPE: AnalysisTargetScope = Object.freeze({
  kind: "entire_domain",
});

/**
 * Carbon #2 stable selection identities shared across datasets, comparisons,
 * analytical model outputs, pinned references, and views (never array indices).
 */
export interface StableSelectionIdentity {
  readonly sampleId?: string;
  readonly itemId?: string;
  readonly branchId?: string;
  readonly fieldId?: string;
  readonly modeId?: string;
}

export type AnalysisInputBinding =
  | ({
      readonly kind: "source_dataset";
      readonly runId: string;
      readonly datasetId: string;
      readonly datasetRevision: string;
      readonly role?: string;
      readonly stageId?: string;
      readonly sourceId?: string;
      readonly sourcePath?: string;
      readonly label?: string;
    } & StableSelectionIdentity)
  | ({
      readonly kind: "instance_output";
      readonly instanceId: string;
      readonly outputId: string;
      readonly outputRevision: string;
      readonly role?: string;
      readonly label?: string;
    } & StableSelectionIdentity)
  | ({
      readonly kind: "analytical_model";
      readonly modelInstanceId: string;
      readonly modelRevision: string;
      readonly role?: string;
      readonly quantityId?: AnalyticalQuantityKind;
      readonly label?: string;
    } & Omit<StableSelectionIdentity, "fieldId">)
  | ({
      readonly kind: "imported_reference";
      readonly referenceId: string;
      readonly fileName: string;
      readonly role?: string;
      readonly label?: string;
    } & Omit<StableSelectionIdentity, "fieldId">);

export type AnalyticalReferenceBindingMode = "link" | "copy" | "pin";

export type AnalyticalLineStyle = "solid" | "dashed" | "dotted";

export interface AnalyticalReferencePresentation {
  readonly visible: boolean;
  readonly colorToken?: string;
  readonly lineStyle?: AnalyticalLineStyle;
}

export type AnalyticalModelApplicabilityStatus =
  | "compatible"
  | "approximation"
  | "outside_validity_range"
  | "incompatible"
  | "unknown";

export type AnalyticalModelValidationStatus =
  | "verified_publication_reproduction"
  | "analytical_limit_tested"
  | "unverified";

export interface PublicationCitationRef {
  readonly authors: string;
  readonly title: string;
  readonly journal: string;
  readonly year: number;
  readonly doi?: string;
  readonly equations?: readonly string[];
}

export const ANALYTICAL_MODEL_CONTRACT_VERSION_V2 = "fullmag.analytical_model_contract.v2";
export const LEGACY_ANALYTICAL_MODEL_CONTRACT_VERSION_V1 = "fullmag.analytical_model_contract.v1";

/**
 * Record-level restoration compatibility (strictly separated from physics
 * `AnalyticalModelValidationStatus` and `AnalyticalModelApplicabilityStatus`).
 */
export type SavedModelCompatibilityStatus =
  | "compatible"
  | "proven_migration"
  | "blocked_read_only";

export interface SavedModelCompatibilityReport {
  readonly status: SavedModelCompatibilityStatus;
  readonly code: string;
  readonly reason: string | null;
  readonly originalModelId: string;
  readonly originalModelVersion: string;
  readonly originalContractVersion?: string | null;
  readonly migratedModelId?: string | null;
  readonly migratedModelVersion?: string | null;
  readonly migratedContractVersion?: string | null;
  readonly migratedFormulationId?: string | null;
  readonly migratedEnabledEffects?: readonly string[] | null;
  readonly migratedParametersSi?: Readonly<Record<string, number>> | null;
}

export interface ScientificModelProvenance {
  readonly contractVersion?: string | null;
  readonly modelId: string;
  readonly modelVersion: string;
  readonly implementationVersion: string;
  readonly formulationId: string;
  readonly enabledEffects: readonly string[];
  readonly effectiveParametersSi: Readonly<Record<string, number>>;
  readonly samplingSpec: Readonly<Record<string, unknown>>;
  readonly publications: readonly PublicationCitationRef[];
  readonly implementationValidationStatus: AnalyticalModelValidationStatus;
  readonly applicabilityStatus: AnalyticalModelApplicabilityStatus;
  readonly applicabilityReasons?: readonly string[];
  readonly evaluatedAtIso?: string;
}

export interface AnalyticalModelCopiedConfig {
  readonly contractVersion?: string | null;
  readonly modelId: string;
  readonly modelVersion: string;
  readonly formulationId: string;
  readonly enabledEffects: readonly string[];
  readonly parametersSi: Readonly<Record<string, number>>;
  readonly label?: string;
  readonly recordCompatibility?: SavedModelCompatibilityReport | null;
  readonly preservedOriginalRecord?: Readonly<Record<string, unknown>> | null;
}

export interface AnalyticalReferencePinnedSnapshot {
  readonly provenance: ScientificModelProvenance;
  readonly quantityKind: AnalyticalQuantityKind;
  readonly evaluatedData: Readonly<Record<string, unknown>>;
  readonly branchId?: string;
  readonly modeId?: string;
  readonly sampleId?: string;
  readonly sampleIds?: readonly string[];
  readonly itemId?: string;
  readonly artifactPath?: string;
  readonly artifactSha256?: string;
  readonly pinnedAtIso: string;
}

export type AnalyticalReferenceComputeStatus = "draft" | "ready" | "stale" | "error";

export interface AnalyticalReferenceBinding {
  readonly referenceId: string;
  readonly label: string;
  readonly bindingMode: AnalyticalReferenceBindingMode;
  readonly quantityKind: AnalyticalQuantityKind;
  readonly role?: string;
  readonly targetModelInstanceId?: string;
  readonly branchId?: string;
  readonly modeId?: string;
  readonly sampleId?: string;
  readonly itemId?: string;
  readonly copiedConfig?: AnalyticalModelCopiedConfig;
  readonly pinnedSnapshot?: AnalyticalReferencePinnedSnapshot;
  readonly presentation: AnalyticalReferencePresentation;
  readonly status: AnalyticalReferenceComputeStatus;
  readonly staleReason?: string | null;
  readonly applicabilityStatus: AnalyticalModelApplicabilityStatus;
  readonly applicabilityReasons: readonly string[];
  readonly evaluatedDatasetId?: string | null;
  readonly evaluatedRevision: number;
  readonly lastError?: string | null;
}

export type AnalysisInstanceStatus =
  | "draft"
  | "running"
  | "ready"
  | "stale"
  | "failed";

export interface AnalysisViewNode {
  readonly viewId: string;
  readonly kind: string;
  readonly label: string;
  readonly outputKey: string;
  /**
   * Explicit `View` vs `Compute` boundary (ADR 0096 Decision 4E):
   * `false` means selecting this view renders immediately with zero backend compute;
   * `true` means data is not materialized yet and requires explicit user Compute.
   */
  readonly requiresCompute: boolean;
  readonly datasetId?: string | null;
  readonly outputRevision?: string | null;
  readonly fieldRefId?: string | null;
  /** Carbon #2 stable selection identity (never use floating-point labels or row indices as identity). */
  readonly sampleId?: string | null;
  readonly itemId?: string | null;
  readonly branchId?: string | null;
  readonly fieldId?: string | null;
  readonly modeId?: string | null;
  /** Optional display subtitle metadata only; never used as view identity. */
  readonly frequencyHz?: number | null;
}

/**
 * Frozen invocation-time configuration captured when Compute starts (Carbon #4).
 * Mid-run draft edits never mutate this snapshot.
 */
export interface AnalysisInvocationSnapshot {
  readonly params: Readonly<Record<string, unknown>>;
  readonly targetScope: AnalysisTargetScope;
  readonly sourceId: string | null;
  readonly sourceRevision: string | null;
  readonly inputBindings: readonly AnalysisInputBinding[];
  readonly methodVersion?: string;
}

export interface AnalysisComputeAttempt {
  readonly attemptId: string;
  readonly operation: string;
  readonly startedAtIso: string;
  readonly invocationSnapshot: AnalysisInvocationSnapshot;
}

export interface AnalysisCommittedSnapshot extends AnalysisInvocationSnapshot {
  readonly operation?: string;
  readonly computeRevision: number;
  readonly resultDatasetId: string | null;
  readonly resultRevision: number;
  readonly computedAtIso: string;
}

export interface AnalysisPresentationSettings {
  readonly colorToken?: string;
  readonly lineStyle?: AnalyticalLineStyle;
  readonly displayUnits?: Readonly<Record<string, string>>;
  readonly xRange?: readonly [number, number] | null;
  readonly yRange?: readonly [number, number] | null;
  readonly yScale?: "linear" | "log";
  readonly colormap?: string;
}

export interface AnalysisInstance {
  readonly instanceId: string;
  readonly moduleId: AnalyzeModuleId;
  readonly label: string;
  readonly folderId: string | null;
  readonly sortOrder: number;
  readonly sourceId: string | null;
  readonly sourceRevision: string | null;
  readonly inputBindings: readonly AnalysisInputBinding[];
  readonly targetScope: AnalysisTargetScope;
  readonly draftParams: Readonly<Record<string, unknown>>;
  readonly committedParams: Readonly<Record<string, unknown>> | null;
  /** Full invocation-time snapshot of the last successful Compute (Carbon #4). */
  readonly committedSnapshot?: AnalysisCommittedSnapshot | null;
  /** Active in-flight Compute attempt freezing invocation-time params/inputs (Carbon #4). */
  readonly activeAttempt?: AnalysisComputeAttempt | null;
  readonly computeRevision: number;
  readonly status: AnalysisInstanceStatus;
  readonly staleReason: string | null;
  readonly resultDatasetId: string | null;
  readonly resultRevision: number;
  readonly views: readonly AnalysisViewNode[];
  readonly activeViewId: string | null;
  readonly analyticalRefs: readonly AnalyticalReferenceBinding[];
  readonly presentation: AnalysisPresentationSettings;
  readonly lastError: string | null;
  readonly createdAtIso: string;
  readonly updatedAtIso: string;
}

export type AnalyticalExecutionMode = "evaluate" | "fit" | "validate";

export type FitParameterMode =
  | { readonly mode: "fixed"; readonly value: number }
  | {
      readonly mode: "fit";
      readonly initial: number;
      readonly lowerBound?: number;
      readonly upperBound?: number;
    };

export interface AnalyticalModelInvocationSnapshot {
  readonly formulationId: string;
  readonly enabledEffects: readonly string[];
  readonly params: Readonly<Record<string, number>>;
  readonly samplingSpec: Readonly<Record<string, unknown>>;
  readonly executionMode: AnalyticalExecutionMode;
  readonly fitParameterModes: Readonly<Record<string, FitParameterMode>>;
}

export interface AnalyticalModelComputeAttempt {
  readonly attemptId: string;
  readonly operation: string;
  readonly startedAtIso: string;
  readonly invocationSnapshot: AnalyticalModelInvocationSnapshot;
}

export interface AnalyticalModelCommittedSnapshot extends AnalyticalModelInvocationSnapshot {
  readonly computeRevision: number;
  readonly resultDatasetId: string | null;
  readonly provenance: ScientificModelProvenance | null;
  readonly computedAtIso: string;
}

export interface AnalyticalModelInstance {
  readonly modelInstanceId: string;
  readonly modelId: string;
  readonly modelVersion: string;
  readonly contractVersion?: string | null;
  readonly label: string;
  readonly folderId: string | null;
  readonly sortOrder: number;
  readonly formulationId: string;
  readonly enabledEffects: readonly string[];
  readonly draftParams: Readonly<Record<string, number>>;
  readonly committedParams: Readonly<Record<string, number>> | null;
  /** Full invocation-time snapshot of the last successful Evaluate/Fit/Validate (Carbon #4). */
  readonly committedSnapshot?: AnalyticalModelCommittedSnapshot | null;
  /** Active in-flight attempt freezing invocation-time model configuration (Carbon #4). */
  readonly activeAttempt?: AnalyticalModelComputeAttempt | null;
  readonly executionMode: AnalyticalExecutionMode;
  readonly fitParameterModes: Readonly<Record<string, FitParameterMode>>;
  readonly samplingSpec: Readonly<Record<string, unknown>>;
  readonly computeRevision: number;
  readonly status: AnalysisInstanceStatus;
  readonly staleReason: string | null;
  readonly resultDatasetId: string | null;
  readonly provenance: ScientificModelProvenance | null;
  /** Record-level restoration compatibility (separate from physics validation & applicability). */
  readonly recordCompatibility?: SavedModelCompatibilityReport | null;
  /** Original raw saved model payload preserved verbatim when record restoration is blocked read-only. */
  readonly preservedOriginalRecord?: Readonly<Record<string, unknown>> | null;
  readonly customLibraryId?: string | null;
  readonly presetId?: string | null;
  readonly presentation: AnalyticalReferencePresentation;
  readonly lastError: string | null;
  readonly createdAtIso: string;
  readonly updatedAtIso: string;
}

export interface WorkspaceGraphValidationIssue {
  readonly code:
    | "duplicate_id"
    | "compute_cycle"
    | "folder_cycle"
    | "dangling_reference"
    | "role_mismatch"
    | "invalid_analytical_ref"
    | "conflicting_v1_v2";
  readonly nodeId: string;
  readonly message: string;
}

export type SolverResultStageStatus =
  | "pending"
  | "running"
  | "partial"
  | "ready"
  | "stale"
  | "failed"
  | "unavailable";

export interface SolverResultProductDescriptor {
  readonly productId: string;
  readonly label: string;
  readonly kind:
    | "time_traces"
    | "magnetization"
    | "saved_fields"
    | "eigenfrequencies"
    | "eigenmodes"
    | "modal_dispersion"
    | "mode_visualization"
    | "hysteresis_loop"
    | "hysteresis_branches"
    | "frequency_response"
    | "dynamic_structure_factor"
    | "parametric_results"
    | "generic_result";
  readonly status: SolverResultStageStatus;
  readonly datasetKind?: AnalysisDatasetKind | null;
  readonly datasetId?: string | null;
  readonly unavailableReason?: string | null;
  readonly requiresSavedFields?: boolean;
}

export interface SolverResultStageNode {
  /** Deterministic node identity keyed by `(sourceId, stageId)` (never stage title or array index). */
  readonly nodeId: string;
  readonly sourceId: string;
  readonly stageId: string;
  readonly stageKind: string;
  readonly label: string;
  readonly entryIndex: number;
  readonly enabled: boolean;
  readonly status: SolverResultStageStatus;
  readonly statusReason?: string | null;
  /** True when an Eigenmodes stage solves across multiple wavevectors (keeps `analysis.eigensolve` identity). */
  readonly isMultiK: boolean;
  /** Effective modal field retention policy (e.g. `spectrum_only` blocks only `Mode Visualization`). */
  readonly fieldRetentionPolicy: "all" | "top_modes" | "stride" | "spectrum_only" | "unknown";
  readonly products: readonly SolverResultProductDescriptor[];
  readonly targetModuleId: AnalyzeModuleId;
  /** Accepted descriptor for this stage. Kept only in the runtime projection. */
  readonly studyStageResult?: StudyStageResult | null;
  readonly artifactId?: string | null;
  readonly runId?: string | null;
  readonly authoredRelation?:
    | "matching_authored_input"
    | "authored_input_changed"
    | "stage_absent"
    | "authoring_unavailable"
    | null;
  readonly isArchiveBacked: boolean;
  /** Optional stage-level metadata for Inspector provenance (zero heavy numeric payloads). */
  readonly metadata?: Readonly<Record<string, unknown>>;
}

export interface AnalysisFolderNode {
  readonly folderId: string;
  readonly label: string;
  readonly section: "analyses" | "analytical-models";
  readonly parentFolderId: string | null;
  readonly sortOrder: number;
  readonly collapsed: boolean;
}

export type AnalyzeTreeSelection =
  | { readonly kind: "none" }
  | { readonly kind: "source"; readonly sourceId: string }
  | {
      readonly kind: "solver-result";
      readonly sourceId: string;
      readonly stageId: string;
      readonly productId?: string | null;
    }
  | { readonly kind: "analytical-model"; readonly modelInstanceId: string }
  | {
      readonly kind: "analysis-instance";
      readonly instanceId: string;
      readonly viewId?: string | null;
    }
  | {
      readonly kind: "analysis-reference";
      readonly instanceId: string;
      readonly referenceId: string;
    }
  | { readonly kind: "folder"; readonly folderId: string };

export interface AnalyzeWorkspaceState {
  readonly sources: readonly AnalysisSource[];
  readonly sourceRevisions: Readonly<Record<string, string>>;
  readonly folders: readonly AnalysisFolderNode[];
  readonly analyticalModels: readonly AnalyticalModelInstance[];
  readonly instances: readonly AnalysisInstance[];
  readonly selection: AnalyzeTreeSelection;
  readonly searchQuery: string;
}

export interface AnalyzeCatalogModuleDescriptor {
  readonly id: AnalyzeModuleId;
  readonly title: string;
  readonly shortTitle: string;
  readonly category: AnalyzeCatalogCategory;
  readonly description: string;
  readonly inputContract: AnalyzeModuleInputContract;
  readonly requiredDatasetKinds: readonly AnalysisDatasetKind[];
  readonly requiresLiveSessionScene?: boolean;
  readonly supportsFemNodal?: boolean;
  readonly acceptedReferenceQuantities: readonly AnalyticalQuantityKind[];
  readonly defaultViewKind: string;
  readonly defaultViewLabel: string;
  readonly isLegacyBridge?: boolean;
}

export interface AnalyticalModelOutputUnitSignature {
  readonly kind: AnalyticalQuantityKind;
  readonly xUnitSi?: string | null;
  readonly yUnitSi: string;
  readonly zUnitSi?: string | null;
  readonly dimensionality: number;
}

export interface AnalyticalModelCatalogSummary {
  readonly modelId: string;
  readonly modelVersion: string;
  readonly contractVersion?: string | null;
  readonly title: string;
  readonly category: string;
  readonly outputQuantities: readonly AnalyticalQuantityKind[];
  readonly outputDescriptors?: readonly AnalyticalModelOutputUnitSignature[];
  readonly supportsEvaluate: boolean;
  readonly supportsFit: boolean;
  readonly supportsValidate: boolean;
  readonly supportsParameterSweep: boolean;
}

export interface ModuleAvailabilityContext {
  readonly activeSource: AnalysisSource | null;
  readonly capabilities: AnalysisSourceCapabilities | null;
  readonly datasets: readonly AnalysisDatasetDescriptor[] | null;
  readonly isInspecting?: boolean;
  readonly isFemNodalTrajectory?: boolean;
  readonly hasLiveSessionScene?: boolean;
  readonly availableInstanceCount?: number;
  readonly availableAnalyticalModelCount?: number;
}

export type ModuleAvailabilityStatus =
  | { readonly status: "available"; readonly reason: null }
  | { readonly status: "inspecting"; readonly reason: string }
  | {
      readonly status: "unavailable";
      readonly reason: string;
      readonly missingRequirements: readonly string[];
    };
