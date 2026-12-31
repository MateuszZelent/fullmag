import type { AnalysisDatasetKind } from "@/kernel/analysis/analysisContextTypes";
import type {
  AnalysisInputBinding,
  AnalyticalReferenceBinding,
  AnalyzeCatalogModuleDescriptor,
} from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";
import {
  supportsParametricCubeAxis,
  type ParametricCubeFieldGateResult,
} from "@/shared/domain/analysis/parametricCubeShared";

/**
 * Modular `Dispersion & IFC` (`analysis.dispersion`) instance contract separating
 * view/branch/contour inspection from `Space-Time FFT` transform computation
 * (spec 36 §4, masterplan Stage 2).
 *
 * Guarantees:
 * - Works on EITHER a ready published dispersion dataset (`dispersion_1d`,
 *   `dispersion_2d_ifc`, `parametric_cube`) OR a parent `Space-Time FFT`
 *   instance output (`dsf_1d` / `dsf_3d`) with zero extra transform recomputation.
 * - Iso-Frequency Contour (`IFC`) view is available ONLY when two wavevector axes
 *   (`kx`, `ky`) are confirmed; 1D inputs expose a concrete unavailability reason.
 * - Analytical overlays (`f_of_k`, `f_of_kx_ky`, `v_g_of_k`) are strictly opt-in via
 *   `analyticalRefs` — NEVER enabled automatically.
 */

export const DISPERSION_IFC_MODULE_DESCRIPTOR: AnalyzeCatalogModuleDescriptor = {
  id: "analysis.dispersion",
  title: "Dispersion & IFC",
  shortTitle: "Dispersion",
  category: "spin-waves",
  description:
    "Inspect dispersion branches f(k), cross-sections, parametric_cube k-slices, and 2D iso-frequency contours from ready solver outputs or a parent Space-Time FFT.",
  inputContract: "single-source",
  requiredDatasetKinds: [
    "dispersion_1d",
    "dispersion_2d_ifc",
    "dsf_1d",
    "dsf_3d",
    "parametric_cube",
  ],
  supportsFemNodal: true,
  acceptedReferenceQuantities: ["f_of_k", "f_of_kx_ky", "v_g_of_k"],
  defaultViewKind: "dispersion-branches",
  defaultViewLabel: "Dispersion f(k)",
};

export type DispersionInputOrigin =
  | {
      readonly kind: "ready-dataset";
      readonly datasetKind: Extract<
        AnalysisDatasetKind,
        "dispersion_1d" | "dispersion_2d_ifc" | "parametric_cube"
      >;
      readonly datasetId: string;
      readonly datasetRevision: string;
      readonly kAxisCount: 1 | 2;
      readonly kCount?: number;
      readonly sweepCaseCount?: number;
    }
  | {
      readonly kind: "parent-space-time-fft";
      readonly parentInstanceId: string;
      readonly outputId: string;
      readonly outputRevision: string;
      readonly outputKind: "dsf_1d" | "dsf_3d";
      readonly kAxisCount: 1 | 2;
    };

export interface DispersionViewCapabilities {
  readonly inputOrigin: DispersionInputOrigin["kind"];
  readonly canShow1DBranches: boolean;
  readonly canShowIfc2D: boolean;
  readonly ifcUnavailableReason: string | null;
  readonly canShowParametricCubeKSlice: boolean;
  readonly parametricUnavailableReason: string | null;
  readonly requiresTransformCompute: false;
  readonly autoAnalyticOverlayEnabled: false;
  readonly activeOptInReferenceIds: readonly string[];
  readonly fieldGate?: ParametricCubeFieldGateResult;
}

/**
 * Resolves available `Dispersion & IFC` views strictly from verified input metadata
 * and opt-in `analyticalRefs` (never auto-enabling analytical curves or triggering
 * Space-Time FFT recomputation).
 */
export function resolveDispersionInstanceCapabilities(
  input: DispersionInputOrigin,
  analyticalRefs: readonly AnalyticalReferenceBinding[] = [],
  fieldGate?: ParametricCubeFieldGateResult,
): DispersionViewCapabilities {
  const hasTwoKAxes = input.kAxisCount >= 2;
  const isParametric = input.kind === "ready-dataset" && input.datasetKind === "parametric_cube";
  const parametricSupport = isParametric
    ? supportsParametricCubeAxis(
        { kCount: input.kCount ?? 0, sweepCaseCount: input.sweepCaseCount ?? 1 },
        "k_axis",
      )
    : { supported: false, reason: "Input is not a parametric_cube dataset." };

  const activeOptInReferenceIds = analyticalRefs
    .filter(
      (ref) =>
        ref.presentation.visible &&
        (ref.quantityKind === "f_of_k" ||
          ref.quantityKind === "f_of_kx_ky" ||
          ref.quantityKind === "v_g_of_k"),
    )
    .map((ref) => ref.referenceId);

  return {
    inputOrigin: input.kind,
    canShow1DBranches: true,
    canShowIfc2D: hasTwoKAxes,
    ifcUnavailableReason: hasTwoKAxes
      ? null
      : "Iso-Frequency Contours (IFC) require two wavevector axes (kx, ky); current input provides only a single 1D k-axis.",
    canShowParametricCubeKSlice: isParametric && parametricSupport.supported,
    parametricUnavailableReason: isParametric ? parametricSupport.reason : null,
    requiresTransformCompute: false,
    autoAnalyticOverlayEnabled: false,
    activeOptInReferenceIds,
    ...(fieldGate ? { fieldGate } : {}),
  };
}

/**
 * Builds a canonical `AnalysisInputBinding` linking `Dispersion & IFC` to either a
 * parent `Space-Time FFT` output or a ready solver dispersion dataset with Carbon #2 IDs.
 */
export function buildDispersionInputBinding(
  origin: DispersionInputOrigin,
  selection?: {
    readonly branchId?: string;
    readonly modeId?: string;
    readonly sampleId?: string;
    readonly runId?: string;
  },
): AnalysisInputBinding {
  if (origin.kind === "parent-space-time-fft") {
    return {
      kind: "instance_output",
      instanceId: origin.parentInstanceId,
      outputId: origin.outputId,
      outputRevision: origin.outputRevision,
      role: "dispersion_input",
      ...(selection?.branchId ? { branchId: selection.branchId } : {}),
      ...(selection?.modeId ? { modeId: selection.modeId } : {}),
      ...(selection?.sampleId ? { sampleId: selection.sampleId } : {}),
    };
  }
  return {
    kind: "source_dataset",
    runId: selection?.runId ?? "saved",
    datasetId: origin.datasetId,
    datasetRevision: origin.datasetRevision,
    role: "dispersion_input",
    ...(selection?.branchId ? { branchId: selection.branchId } : {}),
    ...(selection?.modeId ? { modeId: selection.modeId } : {}),
    ...(selection?.sampleId ? { sampleId: selection.sampleId } : {}),
  };
}
