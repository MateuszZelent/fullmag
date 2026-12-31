import type { LucideIcon } from "lucide-react";

import type {
  AnalysisDatasetKind,
  AnalyzeModuleId,
  AnalyzeModulePlugin,
  AnalyzeSpatialCapabilities,
} from "./analysisContextTypes";
import { evaluateModuleAvailability } from "./workspace/analyzeAvailabilityMatcher";
import type {
  AnalysisInstance,
  AnalyticalQuantityKind,
  AnalyzeCatalogModuleDescriptor,
  ModuleAvailabilityContext,
  ModuleAvailabilityStatus,
  SolverResultStageNode,
} from "./workspace/analyzeWorkspaceTypes";

/** Spectrum-backed views do not own a second computation or source-level tool panels. */
export function spectrumViewInput(instance: AnalysisInstance | null) {
  if (!instance || (instance.moduleId !== "analysis.resonance" && instance.moduleId !== "analysis.dispersion")) {
    return null;
  }
  const link = instance.inputBindings.find((value) => value.kind === "instance_output");
  if (link) return { producerId: link.instanceId, label: link.label, revision: link.outputRevision };
  const plan = instance.draftParams.plannedParentBinding;
  if (plan === undefined) return null;
  const producerId = plan && typeof plan === "object" && "producerInstanceId" in plan &&
    typeof plan.producerInstanceId === "string" ? plan.producerInstanceId : null;
  return { producerId, label: undefined, revision: null };
}

export function describeSpectrumView(instance: AnalysisInstance, instances: readonly AnalysisInstance[]) {
  const link = spectrumViewInput(instance);
  if (!link) return null;
  const parent = instances.find((candidate) => candidate.instanceId === link.producerId);
  const stale = Boolean(link.revision && (
    !parent || parent.status !== "ready" || link.revision !== String(parent.resultRevision) ||
    parent.sourceId !== instance.sourceId || parent.sourceRevision !== instance.sourceRevision
  ));
  const status = stale ? "Stale" : link.revision ? "Linked" :
    parent?.status === "ready" ? "Bind input" : "Awaiting input";
  return {
    source: parent?.label ?? link.label ?? "Missing input",
    revision: link.revision, status, stale,
    singleAxis: parent?.committedSnapshot?.operation === "dispersion_1d",
  };
}

export type AnalyzeInputBindingKind =
  | "source_dataset"
  | "instance_output"
  | "analytical_model"
  | "imported_reference";

export type AnalyzeInputRoleCardinality = "0..1" | "1" | "1..n" | "2..n";

export interface AnalyzeModuleInputRole {
  readonly role: string;
  readonly label: string;
  readonly required: boolean;
  readonly cardinality: AnalyzeInputRoleCardinality;
  readonly acceptedBindingKinds: readonly AnalyzeInputBindingKind[];
  readonly acceptedDatasetKinds?: readonly AnalysisDatasetKind[];
}

export interface AnalyzeModuleMethodDescriptor {
  readonly id: string;
  readonly label: string;
  readonly description?: string;
  readonly requiresFullDataset?: boolean;
  readonly supportsFemNodal?: boolean;
  /** Minimum number of spatial dimensions required (e.g. 2 for 2D IFC / 3D space-time). */
  readonly requiredSpatialAxes?: 0 | 1 | 2 | 3;
}

export interface AnalyzeModuleViewDescriptor {
  readonly id: string;
  readonly label: string;
  readonly outputKey: string;
  readonly requiresComputeByDefault: boolean;
}

export interface ExtendedModuleAvailabilityContext extends ModuleAvailabilityContext {
  readonly solverResults?: readonly SolverResultStageNode[];
  /** Number of confirmed spatial axes on the active source (e.g. 1 for 1D chain, 2 for thin film). */
  readonly spatialAxisCount?: number | null;
  /** True when the active source represents partial/in-progress simulation output. */
  readonly isPartialSource?: boolean;
  /** True when the active source or candidate input is a synthetic fallback preview. */
  readonly isSyntheticSource?: boolean;
  /** Output dataset kinds currently published by other instances in the workspace. */
  readonly availableParentOutputKinds?: readonly AnalysisDatasetKind[];
}

/**
 * Canonical Stage 1C module definition contract (Spec 36 §4).
 *
 * Extends Stage 1A's pure `AnalyzeCatalogModuleDescriptor` with versioned config,
 * typed input roles, method constraints, declared output/view kinds, spatial
 * capabilities, legacy-bridge mapping, and strictly lazy `load()`.
 */
export interface AnalyzeModuleDefinition extends AnalyzeCatalogModuleDescriptor {
  readonly icon: LucideIcon;
  readonly order: number;
  readonly configVersion: string;
  readonly inputRoles: readonly AnalyzeModuleInputRole[];
  readonly methods: readonly AnalyzeModuleMethodDescriptor[];
  readonly outputKinds: readonly AnalysisDatasetKind[];
  readonly viewKinds: readonly AnalyzeModuleViewDescriptor[];
  readonly spatialCapabilities: AnalyzeSpatialCapabilities;
  /** Minimum confirmed spatial axes required by the module's primary operation. */
  readonly minSpatialAxes?: 0 | 1 | 2 | 3;
  /** True when partial/in-progress simulation datasets cannot run this analysis. */
  readonly requiresFullDataset?: boolean;
  /** True when synthetic fallback previews are strictly disallowed as inputs. */
  readonly rejectsSyntheticInputs?: boolean;
  /** Optional underlying legacy plugin ID for transitional adapter bridge (Stage 1C–3). */
  readonly legacyPluginId?: AnalyzeModuleId;
  /** Optional default params template cloned into each new draft instance. */
  readonly defaultDraftParams?: Readonly<Record<string, unknown>>;
  /** Optional module-specific availability refinement layered over fail-closed matching. */
  readonly evaluateAvailability?: (
    context: ExtendedModuleAvailabilityContext,
  ) => ModuleAvailabilityStatus | null;
  /** Strictly lazy import loader; never statically imports plugin code. */
  readonly load: () => Promise<{ readonly default: AnalyzeModulePlugin }>;
}

/**
 * Fail-closed availability evaluation for an `AnalyzeModuleDefinition` (Spec 36 §4).
 *
 * Always produces an explicit concrete `reason` and `missingRequirements[]` whenever
 * `status === "unavailable"` so the catalog, tree, ribbon, and menus expose identical
 * diagnostics without guessing by `source.kind`.
 */
export function evaluateDefinitionAvailability(
  definition: AnalyzeModuleDefinition,
  context: ExtendedModuleAvailabilityContext,
): ModuleAvailabilityStatus {
  if (definition.rejectsSyntheticInputs && context.isSyntheticSource) {
    return {
      status: "unavailable",
      reason: `${definition.title} cannot use synthetic fallback previews as scientific inputs.`,
      missingRequirements: ["Confirmed simulation or reference dataset (non-synthetic)"],
    };
  }

  if (definition.inputContract === "parent-output") {
    const parentKinds = new Set<AnalysisDatasetKind>(
      context.availableParentOutputKinds ?? [],
    );
    const sourceKinds = new Set<AnalysisDatasetKind>([
      ...(context.capabilities?.availableDatasets ?? []),
      ...(context.datasets?.filter((d) => d.sourceId === context.activeSource?.id).map((d) => d.kind) ?? []),
    ]);
    const hasMatch =
      definition.requiredDatasetKinds.length === 0 ||
      definition.requiredDatasetKinds.some(
        (kind) => parentKinds.has(kind) || sourceKinds.has(kind),
      );
    if (!hasMatch) {
      if (context.activeSource && context.isInspecting) {
        return {
          status: "inspecting",
          reason: `Inspecting published datasets for ${context.activeSource.label}…`,
        };
      }
      return {
        status: "unavailable",
        reason: definition.id === "analysis.resonance"
          ? "Compute FFT Spectrum for this source or open a saved resonance spectrum."
          : definition.id === "analysis.dispersion"
            ? "Compute Space-Time FFT for this source or open a saved dispersion dataset."
            : `${definition.title} requires a compatible published output.`,
        missingRequirements: [...definition.requiredDatasetKinds],
      };
    }
  } else {
    const base = evaluateModuleAvailability(definition, context);
    if (base.status !== "available") {
      const awaitingStage = base.status === "inspecting" && context.solverResults?.some(
        (stage) => stage.sourceId === context.activeSource?.id && stage.targetModuleId === definition.id,
      );
      if ((base.status === "unavailable" || awaitingStage) && definition.evaluateAvailability) {
        const refined = definition.evaluateAvailability(context);
        if (refined && refined.status === "unavailable") {
          return refined;
        }
      }
      return base;
    }
  }

  const isPartial = Boolean(context.isPartialSource || context.capabilities?.isPartial);
  if (definition.requiresFullDataset && isPartial) {
    return {
      status: "unavailable",
      reason: `${definition.title} requires a completed dataset; the selected source is partial.`,
      missingRequirements: ["Completed (non-partial) dataset"],
    };
  }

  if (
    definition.minSpatialAxes !== undefined &&
    definition.minSpatialAxes > 0 &&
    context.spatialAxisCount !== undefined &&
    context.spatialAxisCount !== null &&
    context.spatialAxisCount < definition.minSpatialAxes
  ) {
    return {
      status: "unavailable",
      reason: `${definition.title} requires at least ${definition.minSpatialAxes} spatial ${definition.minSpatialAxes === 1 ? "axis" : "axes"}; selected source has ${context.spatialAxisCount}.`,
      missingRequirements: [`At least ${definition.minSpatialAxes} spatial axes`],
    };
  }

  if (definition.evaluateAvailability) {
    const custom = definition.evaluateAvailability(context);
    if (custom !== null) {
      return custom;
    }
  }

  return { status: "available", reason: null };
}

/**
 * Helper to check if a definition accepts a specific analytical quantity kind
 * for `Analytical Models` references without publication-name conditionals.
 */
export function definitionAcceptsQuantity(
  definition: Pick<AnalyzeModuleDefinition, "acceptedReferenceQuantities">,
  quantityKind: AnalyticalQuantityKind,
): boolean {
  return definition.acceptedReferenceQuantities.includes(quantityKind);
}
