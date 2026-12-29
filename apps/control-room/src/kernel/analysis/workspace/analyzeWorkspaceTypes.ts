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

export type AnalysisTargetScope =
  | { readonly kind: "entire_domain" }
  | {
      readonly kind: "ferromagnet";
      readonly objectId: string;
      readonly objectLabel?: string;
    }
  | {
      readonly kind: "region";
      readonly regionId: string;
      readonly regionLabel?: string;
      readonly objectId?: string;
    }
  | {
      readonly kind: "spatial_roi";
      readonly roiBox: readonly [number, number, number, number];
      readonly zRange?: readonly [number, number] | null;
    }
  | {
      readonly kind: "physical_box";
      readonly minM: readonly [number, number, number];
      readonly maxM: readonly [number, number, number];
    }
  | {
      readonly kind: "custom_selection";
      readonly objectId?: string;
      readonly regionId?: string;
      readonly roiBox?: readonly [number, number, number, number] | null;
      readonly zRange?: readonly [number, number] | null;
      readonly minM?: readonly [number, number, number] | null;
      readonly maxM?: readonly [number, number, number] | null;
      readonly nodeIndices?: readonly number[];
    };

export const ENTIRE_DOMAIN_TARGET_SCOPE: AnalysisTargetScope = Object.freeze({
  kind: "entire_domain",
});

export type AnalysisInputBinding =
  | {
      readonly kind: "source_dataset";
      readonly runId: string;
      readonly datasetId: string;
      readonly datasetRevision: string;
      readonly sourceId?: string;
      readonly sourcePath?: string;
      readonly label?: string;
    }
  | {
      readonly kind: "instance_output";
      readonly instanceId: string;
      readonly outputId: string;
      readonly outputRevision: string;
      readonly label?: string;
    }
  | {
      readonly kind: "analytical_model";
      readonly modelInstanceId: string;
      readonly modelRevision: string;
      readonly quantityId?: AnalyticalQuantityKind;
      readonly label?: string;
    }
  | {
      readonly kind: "imported_reference";
      readonly referenceId: string;
      readonly fileName: string;
      readonly label?: string;
    };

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

export interface ScientificModelProvenance {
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
  readonly modelId: string;
  readonly modelVersion: string;
  readonly formulationId: string;
  readonly enabledEffects: readonly string[];
  readonly parametersSi: Readonly<Record<string, number>>;
  readonly label?: string;
}

export interface AnalyticalReferencePinnedSnapshot {
  readonly provenance: ScientificModelProvenance;
  readonly quantityKind: AnalyticalQuantityKind;
  readonly evaluatedData: Readonly<Record<string, unknown>>;
  readonly pinnedAtIso: string;
}

export type AnalyticalReferenceComputeStatus = "draft" | "ready" | "stale" | "error";

export interface AnalyticalReferenceBinding {
  readonly referenceId: string;
  readonly label: string;
  readonly bindingMode: AnalyticalReferenceBindingMode;
  readonly quantityKind: AnalyticalQuantityKind;
  readonly targetModelInstanceId?: string;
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
  readonly fieldRefId?: string | null;
  readonly frequencyHz?: number | null;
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

export interface AnalyticalModelInstance {
  readonly modelInstanceId: string;
  readonly modelId: string;
  readonly modelVersion: string;
  readonly label: string;
  readonly folderId: string | null;
  readonly sortOrder: number;
  readonly formulationId: string;
  readonly enabledEffects: readonly string[];
  readonly draftParams: Readonly<Record<string, number>>;
  readonly committedParams: Readonly<Record<string, number>> | null;
  readonly executionMode: AnalyticalExecutionMode;
  readonly fitParameterModes: Readonly<Record<string, FitParameterMode>>;
  readonly samplingSpec: Readonly<Record<string, unknown>>;
  readonly computeRevision: number;
  readonly status: AnalysisInstanceStatus;
  readonly staleReason: string | null;
  readonly resultDatasetId: string | null;
  readonly provenance: ScientificModelProvenance | null;
  readonly customLibraryId?: string | null;
  readonly presetId?: string | null;
  readonly presentation: AnalyticalReferencePresentation;
  readonly lastError: string | null;
  readonly createdAtIso: string;
  readonly updatedAtIso: string;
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

export interface AnalyticalModelCatalogSummary {
  readonly modelId: string;
  readonly modelVersion: string;
  readonly title: string;
  readonly category: string;
  readonly outputQuantities: readonly AnalyticalQuantityKind[];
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
