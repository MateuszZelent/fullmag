import type { AnalysisDatasetKind } from "../analysisContextTypes";

import type {
  AnalyticalModelCatalogSummary,
  AnalyticalModelOutputUnitSignature,
  AnalyticalQuantityKind,
  AnalyzeCatalogModuleDescriptor,
  ModuleAvailabilityContext,
  ModuleAvailabilityStatus,
} from "./analyzeWorkspaceTypes";

/**
 * Canonical SI unit & dimensionality contract per `AnalyticalQuantityKind`.
 * Ensures host reference compatibility checks BOTH output quantity AND physical SI units.
 */
export const CANONICAL_QUANTITY_UNIT_SIGNATURES: Readonly<
  Record<
    AnalyticalQuantityKind,
    {
      readonly dimensionality: number;
      readonly xUnitSi?: string;
      readonly yUnitSi: string;
      readonly zUnitSi?: string;
    }
  >
> = {
  f_of_H: { dimensionality: 1, xUnitSi: "T", yUnitSi: "Hz" },
  f_of_k: { dimensionality: 1, xUnitSi: "rad/m", yUnitSi: "Hz" },
  f_of_kx_ky: { dimensionality: 2, xUnitSi: "rad/m", yUnitSi: "rad/m", zUnitSi: "Hz" },
  delta_f_of_f: { dimensionality: 1, xUnitSi: "Hz", yUnitSi: "Hz" },
  f0_scalar: { dimensionality: 0, yUnitSi: "Hz" },
  core_orbit_xy_t: { dimensionality: 1, xUnitSi: "m", yUnitSi: "m" },
  chi_of_f: { dimensionality: 1, xUnitSi: "Hz", yUnitSi: "1" },
  v_g_of_k: { dimensionality: 1, xUnitSi: "rad/m", yUnitSi: "m/s" },
  ellipticity_of_H: { dimensionality: 1, xUnitSi: "T", yUnitSi: "1" },
};

function normalizeSiUnit(unit: string | null | undefined): string {
  return (unit ?? "").trim().replace(/\s+/g, "");
}

export function isOutputDescriptorCompatibleWithQuantity(
  descriptor: AnalyticalModelOutputUnitSignature,
  expectedKind: AnalyticalQuantityKind,
): boolean {
  if (descriptor.kind !== expectedKind) return false;
  const sig = CANONICAL_QUANTITY_UNIT_SIGNATURES[expectedKind];
  if (!sig) return true;
  if (descriptor.dimensionality !== sig.dimensionality) return false;
  if (normalizeSiUnit(descriptor.yUnitSi) !== normalizeSiUnit(sig.yUnitSi)) return false;
  if (
    sig.xUnitSi &&
    normalizeSiUnit(descriptor.xUnitSi) !== normalizeSiUnit(sig.xUnitSi)
  ) {
    return false;
  }
  if (
    sig.zUnitSi &&
    normalizeSiUnit(descriptor.zUnitSi) !== normalizeSiUnit(sig.zUnitSi)
  ) {
    return false;
  }
  return true;
}

const DATASET_KIND_HUMAN_LABELS: Readonly<Record<AnalysisDatasetKind, string>> = {
  dispersion_1d: "1D dispersion f(k)",
  dispersion_2d_ifc: "2D iso-frequency contour f(kx, ky)",
  dsf_1d: "1D space-time S(k, f)",
  dsf_3d: "3D space-time S(kx, ky, f)",
  fmr_spectrum: "FMR / spectral response",
  fft_spatial_mode: "Spatial Fourier mode at a selected frequency",
  fmr_field_map: "Field-frequency map P(H, f)",
  eigen_spectrum: "Eigenmode spectrum",
  hysteresis_loop: "Hysteresis M(H) loop",
  saved_scalar_trace: "Scalar time table",
  time_trajectory: "Time-domain trajectory (.zarr / .h5)",
  stft_spectrogram: "STFT spectrogram P(t, f)",
  core_trajectory: "Topological core trajectory",
  folder_sweep_map: "Folder sweep map P(param, f)",
  folder_overlay_bundle: "Multi-run overlay bundle",
  parametric_cube: "Parametric mode cube",
};

function formatDatasetKinds(kinds: readonly AnalysisDatasetKind[]): string {
  return kinds.map((kind) => DATASET_KIND_HUMAN_LABELS[kind] ?? kind).join(" or ");
}

/**
 * Fail-closed availability evaluation for Analyze catalog modules (ADR 0096).
 *
 * Fixes the legacy `RunsCenterWorkspace` optimistic `acceptsSources` bug:
 * - Never enables dataset-dependent modules solely because `source.kind` matches.
 * - Reports explicit `"inspecting"` while capabilities/datasets are still loading.
 * - Explicitly distinguishes FEM nodal trajectories vs regular FDM grids.
 */
export function evaluateModuleAvailability(
  descriptor: AnalyzeCatalogModuleDescriptor,
  context: ModuleAvailabilityContext,
): ModuleAvailabilityStatus {
  if (descriptor.inputContract === "none") {
    return { status: "available", reason: null };
  }

  if (descriptor.requiresLiveSessionScene) {
    if (!context.hasLiveSessionScene) {
      return {
        status: "unavailable",
        reason: `${descriptor.title} requires an active live simulation session with a magnetization state.`,
        missingRequirements: ["Active live session magnetization state"],
      };
    }
    return { status: "available", reason: null };
  }

  if (descriptor.inputContract === "multi-input") {
    return { status: "available", reason: null };
  }

  if (!context.activeSource) {
    if (descriptor.requiredDatasetKinds.length === 0) {
      return { status: "available", reason: null };
    }
    const needed = formatDatasetKinds(descriptor.requiredDatasetKinds);
    return {
      status: "unavailable",
      reason: `Select a data source providing ${needed}.`,
      missingRequirements: [needed],
    };
  }

  if (descriptor.requiredDatasetKinds.length === 0) {
    return { status: "available", reason: null };
  }

  if (context.isInspecting || (context.capabilities === null && context.datasets === null)) {
    return {
      status: "inspecting",
      reason: `Inspecting published datasets for ${context.activeSource.label}…`,
    };
  }

  if (context.isFemNodalTrajectory && descriptor.supportsFemNodal === false) {
    return {
      status: "unavailable",
      reason: `${descriptor.title} requires a regular spatial grid trajectory; FEM nodal trajectories are not supported for this transform.`,
      missingRequirements: ["Regular FDM spatial grid trajectory"],
    };
  }

  const confirmedKinds = new Set<AnalysisDatasetKind>();
  if (context.capabilities) {
    for (const kind of context.capabilities.availableDatasets) {
      confirmedKinds.add(kind);
    }
  }
  if (context.datasets) {
    for (const dataset of context.datasets) {
      confirmedKinds.add(dataset.kind);
    }
  }

  const matched = descriptor.requiredDatasetKinds.some((kind) => confirmedKinds.has(kind));
  if (!matched) {
    const needed = formatDatasetKinds(descriptor.requiredDatasetKinds);
    return {
      status: "unavailable",
      reason: `${context.activeSource.label} does not provide ${needed}.`,
      missingRequirements: [needed],
    };
  }

  return { status: "available", reason: null };
}

/**
 * Quantity-based automatic matching (`Model Outputs <-> Module Accepted Reference Quantities`).
 *
 * Adding a new analytical model to the backend registry automatically surfaces it in every
 * Analyze module whose `acceptedReferenceQuantities` intersect the model's `outputQuantities`.
 */
export function matchCompatibleAnalyticalModels<TModel extends AnalyticalModelCatalogSummary>(
  acceptedReferenceQuantities: readonly AnalyticalQuantityKind[],
  catalogModels: readonly TModel[],
): readonly {
  readonly model: TModel;
  readonly matchedQuantities: readonly AnalyticalQuantityKind[];
}[] {
  if (acceptedReferenceQuantities.length === 0 || catalogModels.length === 0) {
    return [];
  }
  const accepted = new Set<AnalyticalQuantityKind>(acceptedReferenceQuantities);
  const matches: {
    readonly model: TModel;
    readonly matchedQuantities: readonly AnalyticalQuantityKind[];
  }[] = [];

  for (const model of catalogModels) {
    const matchedQuantities = model.outputDescriptors && model.outputDescriptors.length > 0
      ? model.outputDescriptors
          .filter(
            (desc) =>
              accepted.has(desc.kind) &&
              isOutputDescriptorCompatibleWithQuantity(desc, desc.kind),
          )
          .map((desc) => desc.kind)
      : model.outputQuantities.filter((qty) => accepted.has(qty));
    if (matchedQuantities.length > 0) {
      matches.push({ model, matchedQuantities });
    }
  }

  return matches;
}
